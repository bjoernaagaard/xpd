//! Packaging, build-backend, `uv`, and dependency-group planning for `xpd doctor`.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use toml_edit::{Array, DocumentMut, Item, Value};

use super::super::config::{Overlay, ensure_table, nested_table};
use super::super::overlays::hatch_declares_build_hooks;
use super::super::probe::{dockerignore_admits, has_python_module, spdx_expression_defect};
use super::super::spec::EffectiveSpec;
use super::{
    DoctorChange, DoctorConflict, DriftSeverity, ManagedFile, PolicyTier, dep_group_has_package,
    dependency_mentions_package, ensure_array_contains, ensure_str_array_items, item_display,
    package_name_of, project_uses_pytest, severity_for,
};

/// Context paths probed for a `.venv` leak into the Docker build context.
const VENV_CONTEXT_PROBES: [&str; 2] = [".venv/pyvenv.cfg", ".venv/bin/python"];

/// Native build manifests that `uv_build` cannot run.
const NATIVE_MANIFESTS: [&str; 3] = ["Cargo.toml", "CMakeLists.txt", "meson.build"];

/// Read-only inputs shared by the packaging planners.
struct PackagingInputs<'a> {
    root: &'a Path,
    spec: &'a EffectiveSpec,
    waivers: &'a BTreeSet<String>,
}

impl PackagingInputs<'_> {
    /// A finding whose message starts with its exact `id`, routed through [`severity_for`].
    fn conflict(&self, id: &str, tier: PolicyTier, file: &str, detail: &str) -> DoctorConflict {
        DoctorConflict {
            file: PathBuf::from(file),
            message: format!("{id}: {detail}"),
            severity: severity_for(id, tier, self.waivers),
        }
    }
}

pub(super) fn plan_packaging(
    root: &Path,
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
    managed_files: &mut Vec<ManagedFile>,
) -> Result<()> {
    let inputs = PackagingInputs {
        root,
        spec,
        waivers,
    };
    if !spec.packaging.tool_only_pyproject {
        plan_build_backend(&inputs, doc, changes, conflicts)?;
        plan_requires_python(&inputs, doc, changes, conflicts)?;
        plan_pure_lib_metadata(&inputs, doc, conflicts);
        plan_source_include(&inputs, doc, changes)?;
        plan_python_version(&inputs, doc, changes, managed_files);
        plan_src_layout(&inputs, doc, conflicts);
        plan_uv_build_traps(&inputs, doc, conflicts);
    }
    plan_uv_table(doc, spec, waivers, changes)?;
    plan_dependency_groups(root, doc, spec, waivers, changes, conflicts)?;
    plan_container_files(&inputs, conflicts);
    Ok(())
}

fn current_build_backend(doc: &DocumentMut) -> Option<String> {
    nested_table(doc.as_table(), &["build-system"])
        .and_then(|bs| bs.get("build-backend"))
        .and_then(Item::as_str)
        .map(|module| module.trim().to_owned())
}

fn plan_build_backend(
    inputs: &PackagingInputs<'_>,
    doc: &mut DocumentMut,
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
) -> Result<()> {
    let Some(backend) = inputs.spec.packaging.backend else {
        return Ok(());
    };
    let Some(expected_module) = backend.build_backend_module() else {
        return Ok(());
    };
    let current = current_build_backend(doc);
    if current.is_none() && nested_table(doc.as_table(), &["project"]).is_none() {
        return Ok(());
    }
    let switching_from = current
        .as_deref()
        .filter(|module| *module != expected_module);
    if let Some(module) = switching_from
        && let Some(reason) = unsafe_switch_reason(inputs.root, doc, module, backend)
    {
        conflicts.push(inputs.conflict(
            "packaging:unsafe-backend-switch",
            PolicyTier::ComposableOverlay,
            "pyproject.toml",
            &format!(
                "refusing to switch `build-backend = \"{module}\"` to `{expected_module}`: {reason}"
            ),
        ));
        return Ok(());
    }
    let stale = switching_from.map_or(&[][..], backend_owned_names);
    plan_backend_requires(inputs, doc, backend, stale, changes, conflicts)?;
    if current.as_deref() != Some(expected_module) {
        let id = "packaging:build-backend".to_owned();
        let severity = severity_for(&id, PolicyTier::ComposableOverlay, inputs.waivers);
        if severity != DriftSeverity::Waived {
            let bs = ensure_table(doc.as_table_mut(), "build-system")?;
            bs.insert("build-backend", toml_edit::value(expected_module));
        }
        changes.push(DoctorChange {
            id,
            tool: "uv",
            tier: PolicyTier::ComposableOverlay,
            severity,
            path: "build-system.build-backend".to_owned(),
            old: current.unwrap_or_else(|| "<missing>".to_owned()),
            new: expected_module.to_owned(),
            reason: format!("Align build backend with `{}` overlay.", backend.as_str()),
        });
    }
    if backend == Overlay::HatchVcs {
        plan_hatch_vcs_config(inputs, doc, conflicts);
    }
    Ok(())
}

/// Normalized requirement names owned by the backend behind `module`, removed on a safe switch.
fn backend_owned_names(module: &str) -> &'static [&'static str] {
    match module {
        "hatchling.build" => &["hatchling", "hatch-vcs"],
        "uv_build" => &["uv-build"],
        "maturin" => &["maturin"],
        "scikit_build_core.build" => &["scikit-build-core"],
        "mesonpy" => &["meson-python"],
        _ => &[],
    }
}

const fn native_manifest(backend: Overlay) -> Option<&'static str> {
    match backend {
        Overlay::Maturin => Some("Cargo.toml"),
        Overlay::ScikitBuildCore => Some("CMakeLists.txt"),
        Overlay::MesonPython => Some("meson.build"),
        _ => None,
    }
}

/// Why switching `module` to `target` would break the build, classified before any edit.
fn unsafe_switch_reason(
    root: &Path,
    doc: &DocumentMut,
    module: &str,
    target: Overlay,
) -> Option<String> {
    if module != "hatchling.build" {
        let Some(source) = Overlay::from_build_backend(module) else {
            return Some(format!(
                "`{module}` is not a recognized backend, so its build constraints cannot be classified"
            ));
        };
        if native_manifest(source).is_some() {
            return Some(format!(
                "`{module}` builds native code; moving between native backends needs a manual port"
            ));
        }
    }
    if let Some(manifest) = native_manifest(target) {
        return (!root.join(manifest).is_file())
            .then(|| format!("`{}` needs `{manifest}`, which is missing", target.as_str()));
    }
    if target == Overlay::UvBuild {
        return uv_build_switch_blocker(root, doc);
    }
    None
}

fn uv_build_switch_blocker(root: &Path, doc: &DocumentMut) -> Option<String> {
    if let Some(manifest) = NATIVE_MANIFESTS
        .iter()
        .find(|manifest| root.join(manifest).is_file())
    {
        return Some(format!(
            "`{manifest}` declares native build steps that uv_build cannot run"
        ));
    }
    if declares_dynamic_version(doc) {
        return Some(
            "`project.dynamic` lists `version`; uv_build needs a static `project.version`"
                .to_owned(),
        );
    }
    if hatch_declares_build_hooks(doc) {
        return Some("Hatch build hooks would be dropped by uv_build".to_owned());
    }
    if let Some(wheel) = nested_table(
        doc.as_table(),
        &["tool", "hatch", "build", "targets", "wheel"],
    ) {
        let remaps_sources = wheel.contains_key("sources");
        let outside_src = wheel
            .get("packages")
            .and_then(Item::as_array)
            .is_some_and(|packages| {
                packages
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|package| !package.starts_with("src/"))
            });
        if remaps_sources || outside_src {
            return Some("Hatch remaps packages outside `src/`".to_owned());
        }
    }
    let module = uv_build_module_name(doc)?;
    let src = root.join("src");
    let present = src.join(&module).join("__init__.py").is_file()
        || src.join(format!("{module}.py")).is_file();
    (!present).then(|| format!("uv_build expects `src/{module}/__init__.py`, which is missing"))
}

/// The import name `uv_build` packages: `tool.uv.build-backend.module-name` or the normalized project name.
fn uv_build_module_name(doc: &DocumentMut) -> Option<String> {
    if let Some(name) = nested_table(doc.as_table(), &["tool", "uv", "build-backend"])
        .and_then(|table| table.get("module-name"))
        .and_then(Item::as_str)
    {
        return Some(name.to_owned());
    }
    nested_table(doc.as_table(), &["project"])
        .and_then(|project| project.get("name"))
        .and_then(Item::as_str)
        .map(|name| name.to_ascii_lowercase().replace(['-', '.'], "_"))
}

fn declares_dynamic_version(doc: &DocumentMut) -> bool {
    nested_table(doc.as_table(), &["project"])
        .and_then(|project| project.get("dynamic"))
        .and_then(Item::as_array)
        .is_some_and(|dynamic| {
            dynamic
                .iter()
                .filter_map(Value::as_str)
                .any(|f| f == "version")
        })
}

fn plan_hatch_vcs_config(
    inputs: &PackagingInputs<'_>,
    doc: &DocumentMut,
    conflicts: &mut Vec<DoctorConflict>,
) {
    let vcs_source = nested_table(doc.as_table(), &["tool", "hatch", "version"])
        .and_then(|version| version.get("source"))
        .and_then(Item::as_str)
        == Some("vcs");
    let dynamic_version = declares_dynamic_version(doc);
    if (vcs_source && dynamic_version) || hatch_declares_build_hooks(doc) {
        return;
    }
    let detail = if vcs_source {
        "`[tool.hatch.version].source = \"vcs\"` needs `project.dynamic = [\"version\"]`"
    } else {
        "hatch-vcs needs `[tool.hatch.version].source = \"vcs\"` with `project.dynamic = [\"version\"]`, or declared `[tool.hatch.build.hooks]`; without them use `uv-build`"
    };
    conflicts.push(inputs.conflict(
        "packaging:hatch-vcs-config",
        PolicyTier::ComposableOverlay,
        "pyproject.toml",
        detail,
    ));
}

/// One `build-system.requires` edit plan.
#[derive(Debug, Default)]
struct RequiresPlan {
    replacements: Vec<(usize, String)>,
    removals: Vec<usize>,
    appends: Vec<String>,
    disjoint: Vec<String>,
}

impl RequiresPlan {
    fn is_empty(&self) -> bool {
        self.replacements.is_empty() && self.removals.is_empty() && self.appends.is_empty()
    }
}

fn reconcile_requires(
    existing: &[(usize, String)],
    required: &[&str],
    stale: &[&str],
) -> RequiresPlan {
    let required: Vec<Requirement> = required
        .iter()
        .filter_map(|r| Requirement::parse(r))
        .collect();
    let mut plan = RequiresPlan::default();
    for (index, raw) in existing {
        let Some(user) = Requirement::parse(raw) else {
            continue;
        };
        if stale.contains(&user.name.as_str()) && !required.iter().any(|req| req.name == user.name)
        {
            plan.removals.push(*index);
        }
    }
    for req in &required {
        let found = existing.iter().find_map(|(index, raw)| {
            Requirement::parse(raw)
                .filter(|user| user.name == req.name)
                .map(|user| (*index, raw, user))
        });
        match found {
            None => plan.appends.push(req.raw.clone()),
            Some((index, raw, user)) => match user.reconcile(req) {
                Reconcile::Satisfied => {}
                Reconcile::Disjoint => plan.disjoint.push(format!(
                    "`{raw}` is disjoint from required `{}`; widen it by hand",
                    req.raw
                )),
                Reconcile::Merge(merged) => plan.replacements.push((index, merged)),
            },
        }
    }
    plan
}

fn plan_backend_requires(
    inputs: &PackagingInputs<'_>,
    doc: &mut DocumentMut,
    backend: Overlay,
    stale: &[&str],
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
) -> Result<()> {
    let Some(required) = backend.build_backend_requires() else {
        return Ok(());
    };
    let existing: Vec<(usize, String)> = nested_table(doc.as_table(), &["build-system"])
        .and_then(|bs| bs.get("requires"))
        .and_then(Item::as_array)
        .map(|arr| {
            arr.iter()
                .enumerate()
                .filter_map(|(index, value)| value.as_str().map(|s| (index, s.to_owned())))
                .collect()
        })
        .unwrap_or_default();
    let plan = reconcile_requires(&existing, required, stale);
    let id = "packaging:build-backend";
    for detail in &plan.disjoint {
        conflicts.push(inputs.conflict(
            id,
            PolicyTier::ComposableOverlay,
            "pyproject.toml",
            &format!("`build-system.requires` {detail}"),
        ));
    }
    if plan.is_empty() {
        return Ok(());
    }
    let severity = severity_for(id, PolicyTier::ComposableOverlay, inputs.waivers);
    let old: Vec<&str> = existing.iter().map(|(_, raw)| raw.as_str()).collect();
    if severity != DriftSeverity::Waived {
        let bs = ensure_table(doc.as_table_mut(), "build-system")?;
        if !bs.contains_key("requires") {
            bs.insert("requires", toml_edit::value(Array::new()));
        }
        if let Some(arr) = bs.get_mut("requires").and_then(Item::as_array_mut) {
            for (index, merged) in &plan.replacements {
                arr.replace(*index, merged.as_str());
            }
            let mut removals = plan.removals.clone();
            removals.sort_unstable();
            for index in removals.into_iter().rev() {
                arr.remove(index);
            }
            for append in &plan.appends {
                arr.push(append.as_str());
            }
        }
    }
    let mut new: Vec<String> = plan.replacements.iter().map(|(_, s)| s.clone()).collect();
    new.extend(plan.appends.iter().cloned());
    changes.push(DoctorChange {
        id: id.to_owned(),
        tool: "uv",
        tier: PolicyTier::ComposableOverlay,
        severity,
        path: "build-system.requires".to_owned(),
        old: format!("{old:?}"),
        new: format!("{new:?} (removed {} stale backend requirement(s))", plan.removals.len()),
        reason: format!(
            "Hold `{}` build requirements at {required:?} without weakening stricter compatible bounds.",
            backend.as_str()
        ),
    });
    Ok(())
}

/// Whether a version bound includes its own version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    Inclusive,
    Exclusive,
}

/// One PEP 440 version bound with its release segments.
#[derive(Debug, Clone)]
struct Bound {
    text: String,
    release: Vec<u64>,
    inclusive: bool,
}

impl Bound {
    fn new(text: &str, edge: Edge) -> Self {
        let text = text.trim();
        let digits: String = text
            .split_once('!')
            .map_or(text, |(_, rest)| rest)
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let release = digits
            .split('.')
            .filter(|part| !part.is_empty())
            .filter_map(|part| part.parse().ok())
            .collect();
        Self {
            text: text.to_owned(),
            release,
            inclusive: edge == Edge::Inclusive,
        }
    }

    /// The exclusive upper bound one step past `release` minus its last `drop` segments.
    fn bumped(release: &[u64], drop: usize) -> Self {
        let mut head: Vec<u64> = release[..release.len().saturating_sub(drop)].to_vec();
        if let Some(last) = head.last_mut() {
            *last += 1;
        }
        let text = head
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(".");
        Self {
            text,
            release: head,
            inclusive: false,
        }
    }

    fn cmp_release(&self, other: &Self) -> Ordering {
        let len = self.release.len().max(other.release.len());
        (0..len)
            .map(|i| {
                let a = self.release.get(i).copied().unwrap_or(0);
                let b = other.release.get(i).copied().unwrap_or(0);
                a.cmp(&b)
            })
            .find(|ordering| ordering.is_ne())
            .unwrap_or(Ordering::Equal)
    }

    /// Whether `self` as a lower bound is at least as strict as `other`.
    fn lower_at_least(&self, other: &Self) -> bool {
        match self.cmp_release(other) {
            Ordering::Greater => true,
            Ordering::Less => false,
            Ordering::Equal => !self.inclusive || other.inclusive,
        }
    }

    /// Whether `self` as an upper bound is at least as strict as `other`.
    fn upper_at_most(&self, other: &Self) -> bool {
        match self.cmp_release(other) {
            Ordering::Less => true,
            Ordering::Greater => false,
            Ordering::Equal => !self.inclusive || other.inclusive,
        }
    }

    /// Whether an upper bound `self` leaves no version at or above lower bound `lower`.
    fn upper_below(&self, lower: &Self) -> bool {
        match self.cmp_release(lower) {
            Ordering::Less => true,
            Ordering::Greater => false,
            Ordering::Equal => !(self.inclusive && lower.inclusive),
        }
    }
}

/// Outcome of comparing a user requirement with a required backend bound.
#[derive(Debug)]
enum Reconcile {
    Satisfied,
    Disjoint,
    Merge(String),
}

/// A PEP 508 requirement reduced to its normalized name, tightest bounds, and marker.
#[derive(Debug, Clone)]
struct Requirement {
    raw: String,
    spelled: String,
    name: String,
    lower: Option<Bound>,
    upper: Option<Bound>,
    excluded: Vec<String>,
    marker: Option<String>,
    direct: bool,
}

/// PEP 503 name normalization: lowercase with runs of `-`, `_`, `.` collapsed to `-`.
fn normalize_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut separator = false;
    for ch in name.chars() {
        if matches!(ch, '-' | '_' | '.') {
            separator = true;
        } else {
            if separator && !out.is_empty() {
                out.push('-');
            }
            separator = false;
            out.push(ch.to_ascii_lowercase());
        }
    }
    out
}

impl Requirement {
    fn parse(raw: &str) -> Option<Self> {
        let (body, marker) = match raw.split_once(';') {
            Some((body, marker)) => (body.trim(), Some(marker.trim().to_owned())),
            None => (raw.trim(), None),
        };
        let name_end = body
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
            .unwrap_or(body.len());
        if name_end == 0 {
            return None;
        }
        let mut rest = body[name_end..].trim();
        if rest.starts_with('[') {
            rest = rest.find(']').map_or("", |end| rest[end + 1..].trim());
        }
        let mut req = Self {
            raw: raw.trim().to_owned(),
            spelled: body[..name_end].to_owned(),
            name: normalize_name(&body[..name_end]),
            lower: None,
            upper: None,
            excluded: Vec::new(),
            marker,
            direct: rest.starts_with('@'),
        };
        if req.direct {
            return Some(req);
        }
        let rest = rest.trim_start_matches('(').trim_end_matches(')');
        for clause in rest.split(',').map(str::trim).filter(|c| !c.is_empty()) {
            req.add_clause(clause);
        }
        Some(req)
    }

    fn add_clause(&mut self, clause: &str) {
        let ops = ["===", "~=", "==", "!=", "<=", ">=", "<", ">"];
        let Some(op) = ops.iter().find(|op| clause.starts_with(**op)) else {
            return;
        };
        let version = clause[op.len()..].trim();
        match *op {
            ">=" => self.tighten_lower(Bound::new(version, Edge::Inclusive)),
            ">" => self.tighten_lower(Bound::new(version, Edge::Exclusive)),
            "<=" => self.tighten_upper(Bound::new(version, Edge::Inclusive)),
            "<" => self.tighten_upper(Bound::new(version, Edge::Exclusive)),
            "!=" => self.excluded.push(clause.to_owned()),
            "~=" => {
                let lower = Bound::new(version, Edge::Inclusive);
                let upper = Bound::bumped(&lower.release, 1);
                self.tighten_lower(lower);
                self.tighten_upper(upper);
            }
            _ => {
                if let Some(prefix) = version.strip_suffix(".*") {
                    let lower = Bound::new(prefix, Edge::Inclusive);
                    let upper = Bound::bumped(&lower.release, 0);
                    self.tighten_lower(lower);
                    self.tighten_upper(upper);
                } else {
                    self.tighten_lower(Bound::new(version, Edge::Inclusive));
                    self.tighten_upper(Bound::new(version, Edge::Inclusive));
                }
            }
        }
    }

    fn tighten_lower(&mut self, bound: Bound) {
        if self
            .lower
            .as_ref()
            .is_none_or(|current| !current.lower_at_least(&bound))
        {
            self.lower = Some(bound);
        }
    }

    fn tighten_upper(&mut self, bound: Bound) {
        if self
            .upper
            .as_ref()
            .is_none_or(|current| !current.upper_at_most(&bound))
        {
            self.upper = Some(bound);
        }
    }

    /// Compares normalized bounds of `self` (user) against `req` (required backend floor/cap).
    fn reconcile(&self, req: &Self) -> Reconcile {
        if self.direct {
            return Reconcile::Satisfied;
        }
        let floor_ok = match (&req.lower, &self.lower) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(required), Some(user)) => user.lower_at_least(required),
        };
        let cap_ok = match (&req.upper, &self.upper) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(required), Some(user)) => user.upper_at_most(required),
        };
        if floor_ok && cap_ok {
            return Reconcile::Satisfied;
        }
        let below = matches!((&self.upper, &req.lower), (Some(u), Some(l)) if u.upper_below(l));
        let above = matches!((&req.upper, &self.lower), (Some(u), Some(l)) if u.upper_below(l));
        if below || above {
            return Reconcile::Disjoint;
        }
        let mut merged = self.clone();
        if let Some(lower) = &req.lower {
            merged.tighten_lower(lower.clone());
        }
        if let Some(upper) = &req.upper {
            merged.tighten_upper(upper.clone());
        }
        Reconcile::Merge(merged.render(&req.spelled))
    }

    fn render(&self, spelled: &str) -> String {
        let mut clauses = Vec::new();
        if let Some(lower) = &self.lower {
            clauses.push(format!(
                "{}{}",
                if lower.inclusive { ">=" } else { ">" },
                lower.text
            ));
        }
        if let Some(upper) = &self.upper {
            clauses.push(format!(
                "{}{}",
                if upper.inclusive { "<=" } else { "<" },
                upper.text
            ));
        }
        clauses.extend(self.excluded.iter().cloned());
        let marker = self
            .marker
            .as_ref()
            .map_or_else(String::new, |marker| format!("; {marker}"));
        format!("{spelled}{}{marker}", clauses.join(","))
    }
}

fn plan_requires_python(
    inputs: &PackagingInputs<'_>,
    doc: &mut DocumentMut,
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
) -> Result<()> {
    let Some(project) = nested_table(doc.as_table(), &["project"]) else {
        return Ok(());
    };
    let req_py = project
        .get("requires-python")
        .and_then(Item::as_str)
        .map(str::to_owned);
    if let Some(ref floor) = req_py {
        if floor.contains('<') {
            let id = "packaging:no-python-upper-bound".to_owned();
            conflicts.push(DoctorConflict {
                file: PathBuf::from("pyproject.toml"),
                message: format!(
                    "`project.requires-python = \"{floor}\"` sets a speculative upper bound; remove `<...`"
                ),
                severity: severity_for(&id, PolicyTier::StrictCore, inputs.waivers),
            });
        }
        return Ok(());
    }
    let id = "packaging:requires-python".to_owned();
    let python_floor = &inputs.spec.packaging.python_floor;
    let severity = severity_for(&id, PolicyTier::StrictCore, inputs.waivers);
    if severity != DriftSeverity::Waived {
        let proj = ensure_table(doc.as_table_mut(), "project")?;
        proj.insert("requires-python", toml_edit::value(python_floor.as_str()));
    }
    changes.push(DoctorChange {
        id,
        tool: "uv",
        tier: PolicyTier::StrictCore,
        severity,
        path: "project.requires-python".to_owned(),
        old: "<missing>".to_owned(),
        new: python_floor.clone(),
        reason: "Declare explicit Python floor without upper cap.".to_owned(),
    });
    Ok(())
}

fn plan_pure_lib_metadata(
    inputs: &PackagingInputs<'_>,
    doc: &DocumentMut,
    conflicts: &mut Vec<DoctorConflict>,
) {
    let Some(project) = nested_table(doc.as_table(), &["project"]) else {
        return;
    };
    let packaging = &inputs.spec.packaging;
    if packaging.require_urls {
        let has_urls = project
            .get("urls")
            .and_then(Item::as_table_like)
            .is_some_and(|urls| !urls.is_empty());
        if !has_urls {
            conflicts.push(inputs.conflict(
                "packaging:project-urls",
                PolicyTier::ComposableOverlay,
                "pyproject.toml",
                "pure-lib overlay requires a nonempty `[project.urls]` table with the project's real URLs",
            ));
        }
    }
    if packaging.require_pep639_license {
        let mut defects = license_defects(project.get("license"));
        defects.extend(license_files_defects(project.get("license-files")));
        if !defects.is_empty() {
            conflicts.push(inputs.conflict(
                "packaging:pep639-license",
                PolicyTier::ComposableOverlay,
                "pyproject.toml",
                &defects.join("; "),
            ));
        }
    }
    if packaging.require_py_typed && !has_any_py_typed(inputs.root) {
        conflicts.push(inputs.conflict(
            "packaging:py-typed",
            PolicyTier::ComposableOverlay,
            "src",
            "pure-lib overlay requires the PEP 561 marker `src/<pkg>/py.typed`",
        ));
    }
}

fn license_defects(license: Option<&Item>) -> Vec<String> {
    match license {
        None => vec!["`project.license` is missing; set a PEP 639 SPDX expression string".to_owned()],
        Some(item) => match item.as_str() {
            Some(expression) => spdx_expression_defect(expression)
                .map(|defect| format!("`project.license = \"{expression}\"`: {defect}"))
                .into_iter()
                .collect(),
            None if item.is_table_like() => vec![
                "`project.license` uses the legacy `{text|file}` table; replace it with a PEP 639 SPDX expression string".to_owned(),
            ],
            None => vec!["`project.license` must be a PEP 639 SPDX expression string".to_owned()],
        },
    }
}

fn license_files_defects(license_files: Option<&Item>) -> Vec<String> {
    let Some(item) = license_files else {
        return vec![
            "`project.license-files` is missing; list the license files, such as `[\"LICENSE\"]`"
                .to_owned(),
        ];
    };
    let Some(array) = item.as_array() else {
        return vec!["`project.license-files` must be an array of glob strings".to_owned()];
    };
    if array.is_empty() {
        return vec!["`project.license-files` is empty".to_owned()];
    }
    let mut defects = Vec::new();
    if array.iter().any(|value| value.as_str().is_none()) {
        defects.push("`project.license-files` holds a non-string entry".to_owned());
    }
    if array
        .iter()
        .filter_map(Value::as_str)
        .any(|glob| glob.trim().is_empty())
    {
        defects.push("`project.license-files` holds a blank entry".to_owned());
    }
    defects
}

fn plan_source_include(
    inputs: &PackagingInputs<'_>,
    doc: &mut DocumentMut,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let packaging = &inputs.spec.packaging;
    if packaging.uv_source_include.is_empty() || packaging.backend != Some(Overlay::UvBuild) {
        return Ok(());
    }
    let required: Vec<&str> = packaging
        .uv_source_include
        .iter()
        .map(String::as_str)
        .collect();
    ensure_str_array_items(
        doc,
        &["tool", "uv", "build-backend"],
        "source-include",
        &required,
        "uv",
        "packaging:source-include",
        PolicyTier::ComposableOverlay,
        inputs.waivers,
        changes,
    )
}

fn is_maturin_binary(doc: &DocumentMut) -> bool {
    nested_table(doc.as_table(), &["tool", "maturin"])
        .and_then(|maturin| maturin.get("bindings"))
        .and_then(Item::as_str)
        == Some("bin")
}

/// A `[project]` that ships Python modules: not tool-only and not a maturin `bindings = "bin"` binary.
fn ships_python_modules(doc: &DocumentMut) -> bool {
    nested_table(doc.as_table(), &["project"]).is_some() && !is_maturin_binary(doc)
}

/// The `major.minor` pin for `.python-version`, read from `requires-python` or the spec floor.
fn python_version_pin(doc: &DocumentMut, floor: &str) -> String {
    let declared = nested_table(doc.as_table(), &["project"])
        .and_then(|project| project.get("requires-python"))
        .and_then(Item::as_str)
        .unwrap_or(floor);
    [declared, floor]
        .iter()
        .find_map(|text| {
            let start = text.find(|c: char| c.is_ascii_digit())?;
            let digits: String = text[start..]
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            let mut parts = digits.split('.').filter(|part| !part.is_empty());
            Some(format!("{}.{}", parts.next()?, parts.next()?))
        })
        .unwrap_or_else(|| "3.14".to_owned())
}

fn plan_python_version(
    inputs: &PackagingInputs<'_>,
    doc: &DocumentMut,
    changes: &mut Vec<DoctorChange>,
    managed_files: &mut Vec<ManagedFile>,
) {
    if !ships_python_modules(doc) || inputs.root.join(".python-version").is_file() {
        return;
    }
    let id = "packaging:python-version".to_owned();
    let pin = python_version_pin(doc, &inputs.spec.packaging.python_floor);
    let severity = severity_for(&id, PolicyTier::StrictCore, inputs.waivers);
    let reason = "packaging:python-version: projects carry a root `.python-version` pinned to their Python floor".to_owned();
    if severity != DriftSeverity::Waived {
        managed_files.push(ManagedFile {
            path: PathBuf::from(".python-version"),
            before: None,
            after: format!("{pin}\n"),
            reason: reason.clone(),
        });
    }
    changes.push(DoctorChange {
        id,
        tool: "uv",
        tier: PolicyTier::StrictCore,
        severity,
        path: ".python-version".to_owned(),
        old: "<missing>".to_owned(),
        new: pin,
        reason,
    });
}

fn plan_src_layout(
    inputs: &PackagingInputs<'_>,
    doc: &DocumentMut,
    conflicts: &mut Vec<DoctorConflict>,
) {
    if !ships_python_modules(doc) {
        return;
    }
    let source_dir = nested_table(doc.as_table(), &["tool", "maturin"])
        .and_then(|maturin| maturin.get("python-source"))
        .and_then(Item::as_str)
        .unwrap_or("src")
        .trim_end_matches('/')
        .to_owned();
    if has_python_module(&inputs.root.join(&source_dir)) {
        return;
    }
    conflicts.push(inputs.conflict(
        "packaging:src-layout",
        PolicyTier::StrictCore,
        &source_dir,
        &format!(
            "`{source_dir}/` holds no Python module or package; put importable code at `{source_dir}/<module>.py` or `{source_dir}/<pkg>/__init__.py`"
        ),
    ));
}

fn plan_uv_build_traps(
    inputs: &PackagingInputs<'_>,
    doc: &DocumentMut,
    conflicts: &mut Vec<DoctorConflict>,
) {
    if inputs.spec.packaging.backend != Some(Overlay::UvBuild)
        || current_build_backend(doc).is_some_and(|module| module != "uv_build")
    {
        return;
    }
    if nested_table(doc.as_table(), &["tool", "uv", "build-backend"])
        .is_some_and(|table| table.contains_key("wheel-include"))
    {
        conflicts.push(inputs.conflict(
            "packaging:uv-build-wheel-include",
            PolicyTier::ComposableOverlay,
            "pyproject.toml",
            "`tool.uv.build-backend.wheel-include` is not a uv_build setting, so its files never reach the wheel; use `source-include`, `data`, or `wheel-exclude`",
        ));
    }
    if declares_dynamic_version(doc) {
        conflicts.push(inputs.conflict(
            "packaging:uv-build-dynamic-version",
            PolicyTier::ComposableOverlay,
            "pyproject.toml",
            "uv_build cannot compute a dynamic `version`; drop `version` from `project.dynamic` and set a static `project.version`",
        ));
    }
}

fn plan_container_files(inputs: &PackagingInputs<'_>, conflicts: &mut Vec<DoctorConflict>) {
    if !inputs.spec.packaging.require_container_files {
        return;
    }
    for name in ["Dockerfile", ".dockerignore"] {
        if !inputs.root.join(name).is_file() {
            conflicts.push(inputs.conflict(
                "packaging:container-files",
                PolicyTier::ComposableOverlay,
                name,
                &format!("container overlay requires `{name}` at the repository root"),
            ));
        }
    }
    let Ok(rules) = fs::read_to_string(inputs.root.join(".dockerignore")) else {
        return;
    };
    if let Some(leak) = VENV_CONTEXT_PROBES
        .iter()
        .find(|path| dockerignore_admits(&rules, path))
    {
        conflicts.push(inputs.conflict(
            "packaging:container-dockerignore-venv",
            PolicyTier::ComposableOverlay,
            ".dockerignore",
            &format!(
                "ordered `.dockerignore` rules admit `{leak}` into the Docker build context; end the file with a `.venv` exclusion"
            ),
        ));
    }
}

fn plan_uv_table(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let current_excl = nested_table(doc.as_table(), &["tool", "uv"])
        .and_then(|uv| uv.get("exclude-newer"))
        .map(item_display);
    let expected_excl = format!("\"{}\"", spec.packaging.exclude_newer);
    if current_excl.as_deref() != Some(expected_excl.as_str()) {
        let id = "uv:exclude-newer".to_owned();
        let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
        if severity != DriftSeverity::Waived {
            let tool = ensure_table(doc.as_table_mut(), "tool")?;
            let uv = ensure_table(tool, "uv")?;
            uv.insert(
                "exclude-newer",
                toml_edit::value(spec.packaging.exclude_newer.as_str()),
            );
        }
        changes.push(DoctorChange {
            id,
            tool: "uv",
            tier: PolicyTier::StrictCore,
            severity,
            path: "tool.uv.exclude-newer".to_owned(),
            old: current_excl.unwrap_or_else(|| "<missing>".to_owned()),
            new: expected_excl,
            reason: "Enforce 3-day supply-chain cooldown on dependency resolution.".to_owned(),
        });
    }

    let current_idx = nested_table(doc.as_table(), &["tool", "uv"])
        .and_then(|uv| uv.get("index-strategy"))
        .and_then(Item::as_str)
        .map(str::to_owned);
    if current_idx.as_deref() != Some(spec.packaging.index_strategy.as_str()) {
        let id = "uv:index-strategy".to_owned();
        let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
        if severity != DriftSeverity::Waived {
            let tool = ensure_table(doc.as_table_mut(), "tool")?;
            let uv = ensure_table(tool, "uv")?;
            uv.insert(
                "index-strategy",
                toml_edit::value(spec.packaging.index_strategy.as_str()),
            );
        }
        changes.push(DoctorChange {
            id,
            tool: "uv",
            tier: PolicyTier::StrictCore,
            severity,
            path: "tool.uv.index-strategy".to_owned(),
            old: current_idx.unwrap_or_else(|| "<missing>".to_owned()),
            new: spec.packaging.index_strategy.clone(),
            reason: "Pin `first-index` strategy to prevent dependency confusion.".to_owned(),
        });
    }

    let has_dev_default = nested_table(doc.as_table(), &["tool", "uv"])
        .and_then(|uv| uv.get("default-groups"))
        .and_then(Item::as_array)
        .is_some_and(|arr| arr.iter().filter_map(Value::as_str).any(|g| g == "dev"));
    if !has_dev_default {
        let id = "uv:default-groups".to_owned();
        let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
        if severity != DriftSeverity::Waived {
            let tool = ensure_table(doc.as_table_mut(), "tool")?;
            let uv = ensure_table(tool, "uv")?;
            ensure_array_contains(uv, "default-groups", &["dev"])?;
        }
        changes.push(DoctorChange {
            id,
            tool: "uv",
            tier: PolicyTier::StrictCore,
            severity,
            path: "tool.uv.default-groups".to_owned(),
            old: "<missing dev>".to_owned(),
            new: "[\"dev\"]".to_owned(),
            reason: "Include `dev` in `[tool.uv].default-groups`.".to_owned(),
        });
    }
    Ok(())
}

fn plan_dependency_groups(
    root: &Path,
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
) -> Result<()> {
    for forbidden in &spec.pytest.forbidden_plugins {
        if dependency_mentions_package(doc, forbidden) {
            let id = format!("pytest:forbid-plugin:{forbidden}");
            conflicts.push(DoctorConflict {
                file: PathBuf::from("pyproject.toml"),
                message: format!("forbidden test plugin `{forbidden}` declared in dependencies"),
                severity: severity_for(&id, PolicyTier::StrictCore, waivers),
            });
        }
    }

    if spec.packaging.tool_only_pyproject {
        return Ok(());
    }

    let uses_pytest = project_uses_pytest(root, doc);
    let mut missing_dev = Vec::new();
    for (pkg, req) in &spec.packaging.dev_requirements {
        if pkg == "pytest" && !uses_pytest {
            continue;
        }
        if !dep_group_has_package(doc, "dev", pkg) {
            missing_dev.push(req.clone());
        }
    }
    if !missing_dev.is_empty() {
        let id = "uv:dev-group".to_owned();
        let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
        if severity != DriftSeverity::Waived {
            let groups = ensure_table(doc.as_table_mut(), "dependency-groups")?;
            let refs: Vec<&str> = missing_dev.iter().map(String::as_str).collect();
            ensure_array_contains(groups, "dev", &refs)?;
        }
        changes.push(DoctorChange {
            id,
            tool: "uv",
            tier: PolicyTier::StrictCore,
            severity,
            path: "dependency-groups.dev".to_owned(),
            old: "<missing required tools>".to_owned(),
            new: missing_dev.join(", "),
            reason: "Declare bounded dev toolchain requirements locked in `uv.lock`.".to_owned(),
        });
    }

    for (group, reqs) in &spec.packaging.extra_groups {
        let missing: Vec<&str> = reqs
            .iter()
            .filter(|req| !dep_group_has_package(doc, group, package_name_of(req)))
            .map(String::as_str)
            .collect();
        if !missing.is_empty() {
            let id = format!("uv:group:{group}");
            let severity = severity_for(&id, PolicyTier::ComposableOverlay, waivers);
            if severity != DriftSeverity::Waived {
                let groups = ensure_table(doc.as_table_mut(), "dependency-groups")?;
                ensure_array_contains(groups, group, &missing)?;
            }
            changes.push(DoctorChange {
                id,
                tool: "uv",
                tier: PolicyTier::ComposableOverlay,
                severity,
                path: format!("dependency-groups.{group}"),
                old: "<missing overlay deps>".to_owned(),
                new: missing.join(", "),
                reason: format!("Populate composable `{group}` dependency group."),
            });
        }
    }
    Ok(())
}

fn has_any_py_typed(root: &Path) -> bool {
    let Ok(entries) = fs::read_dir(root.join("src")) else {
        return false;
    };
    entries
        .flatten()
        .any(|entry| entry.path().join("py.typed").is_file())
}
