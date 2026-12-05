//! `ty` 1.1.0 configuration, overrides, dev-group floor, and Python source scanning for `xpd doctor`.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use globset::GlobBuilder;
use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, Value};

use super::super::config::{Waiver, nested_table};
use super::super::spec::{EffectiveSpec, TY_RELEASE, TyOverride};
use super::{
    BoolTarget, DoctorChange, DoctorConflict, DriftSeverity, PolicyTier, bool_target, ensure_path,
    item_display, set_bool_key, set_str_key, severity_for, severity_for_path,
};

/// Every rule name `ty 1.1.0` accepts, from `ty explain rule --output-format json`.
const TY_RULES: [&str; 163] = [
    "abstract-and-final-method",
    "abstract-class-instantiation",
    "abstract-method-call",
    "abstract-method-in-final-class",
    "ambiguous-protocol-member",
    "assert-type-unspellable-subtype",
    "blanket-ignore-comment",
    "call-to-function-with-unknown-signature",
    "conflicting-declarations",
    "conflicting-metaclass",
    "cyclic-class-definition",
    "cyclic-type-alias-definition",
    "deprecated",
    "disjoint-cast",
    "disjoint-type-is-narrowing",
    "division-by-zero",
    "duplicate-base",
    "duplicate-kw-only",
    "dynamic-function-decorator-return",
    "escape-character-in-forward-annotation",
    "experimental-syntax",
    "final-on-non-method",
    "final-without-value",
    "implicit-string-concatenation-in-annotation",
    "import-not-found",
    "incompatible-attribute-override",
    "incompatible-method-override",
    "incompatible-mutable-override",
    "incompatible-property-override",
    "inconsistent-mro",
    "inconsistent-overload-decorator",
    "inconsistent-overload-implementation",
    "index-out-of-bounds",
    "ineffective-final",
    "instance-layout-conflict",
    "invalid-argument-type",
    "invalid-assignment",
    "invalid-attribute-access",
    "invalid-await",
    "invalid-base",
    "invalid-context-manager",
    "invalid-dataclass",
    "invalid-dataclass-field-order",
    "invalid-dataclass-override",
    "invalid-dataclass-post-init",
    "invalid-declaration",
    "invalid-enum-member-annotation",
    "invalid-exception-caught",
    "invalid-explicit-override",
    "invalid-explicit-return",
    "invalid-frozen-dataclass-subclass",
    "invalid-generator-return-type",
    "invalid-generic-class",
    "invalid-generic-enum",
    "invalid-ignore-comment",
    "invalid-implicit-return",
    "invalid-implicit-return-in-function-with-stub-body",
    "invalid-init-type-variable",
    "invalid-legacy-positional-parameter",
    "invalid-legacy-type-variable",
    "invalid-match-pattern",
    "invalid-metaclass",
    "invalid-module-getattr-call",
    "invalid-named-tuple",
    "invalid-named-tuple-override",
    "invalid-newtype",
    "invalid-parameter-default",
    "invalid-paramspec",
    "invalid-protocol",
    "invalid-raise",
    "invalid-super-argument",
    "invalid-syntax-in-forward-annotation",
    "invalid-total-ordering",
    "invalid-type-alias-type",
    "invalid-type-arguments",
    "invalid-type-checking-constant",
    "invalid-type-form",
    "invalid-type-guard-definition",
    "invalid-type-variable-bound",
    "invalid-type-variable-constraints",
    "invalid-type-variable-default",
    "invalid-typed-dict-field",
    "invalid-typed-dict-header",
    "invalid-typed-dict-key",
    "invalid-typed-dict-statement",
    "invalid-yield",
    "isinstance-against-protocol",
    "isinstance-against-typed-dict",
    "lost-keyword-for-regular-parameter",
    "mismatched-enum-name",
    "mismatched-namedtuple-name",
    "mismatched-newtype-name",
    "mismatched-paramspec-name",
    "mismatched-sentinel-name",
    "mismatched-type-alias-name",
    "mismatched-typeddict-name",
    "mismatched-typevar-name",
    "mismatched-typevartuple-name",
    "misplaced-overload-decorator",
    "missing-argument",
    "missing-attribute",
    "missing-direct-dependency",
    "missing-module-member",
    "missing-overload-implementation",
    "missing-override-decorator",
    "missing-slot",
    "missing-type-argument",
    "missing-typed-dict-key",
    "missing-union-attribute",
    "no-matching-overload",
    "non-callable-init-subclass",
    "non-literal-typed-dict-key",
    "not-callable",
    "not-iterable",
    "not-subscriptable",
    "override-of-final-method",
    "override-of-final-variable",
    "parameter-already-assigned",
    "positional-only-parameter-as-kwarg",
    "possibly-missing-attribute",
    "possibly-missing-implicit-call",
    "possibly-missing-import",
    "possibly-missing-submodule",
    "possibly-unresolved-reference",
    "pydantic-discarded-extra-argument",
    "raw-string-type-annotation",
    "redundant-cast",
    "redundant-condition",
    "redundant-condition-strict",
    "redundant-final-classvar",
    "renamed-rule-in-ignore-comment",
    "shadowed-type-variable",
    "single-overload",
    "static-assert-error",
    "subclass-of-dataclass-with-order",
    "subclass-of-final-class",
    "super-call-in-named-tuple-method",
    "suspicious-type-is-narrowing",
    "too-many-positional-arguments",
    "truthiness-test-of-callable",
    "truthiness-test-of-iterable",
    "truthiness-test-of-none-union",
    "type-assertion-failure",
    "unavailable-implicit-super-arguments",
    "unbound-type-variable",
    "undefined-reveal",
    "unknown-argument",
    "unknown-rule-in-ignore-comment",
    "unknown-typed-dict-constructor-key",
    "unresolved-global",
    "unresolved-reference",
    "unsound-assignment",
    "unsound-return",
    "unsound-yield",
    "unsupported-base",
    "unsupported-bool-conversion",
    "unsupported-dynamic-base",
    "unsupported-operator",
    "unused-awaitable",
    "unused-ignore-comment",
    "unused-type-ignore-comment",
    "useless-overload-body",
    "zero-stepsize-in-slice",
];

/// Old rule names `ty 1.1.0` reports as `warning[renamed-rule]`, paired with their current name.
const RENAMED_TY_RULES: [(&str, &str); 16] = [
    ("call-abstract-method", "abstract-method-call"),
    ("call-non-callable", "not-callable"),
    (
        "call-top-callable",
        "call-to-function-with-unknown-signature",
    ),
    ("dataclass-field-order", "invalid-dataclass-field-order"),
    (
        "empty-body",
        "invalid-implicit-return-in-function-with-stub-body",
    ),
    (
        "ignore-comment-unknown-rule",
        "unknown-rule-in-ignore-comment",
    ),
    (
        "implicit-concatenated-string-type-annotation",
        "implicit-string-concatenation-in-annotation",
    ),
    (
        "invalid-attribute-override",
        "incompatible-attribute-override",
    ),
    ("invalid-key", "invalid-typed-dict-key"),
    ("invalid-method-override", "incompatible-method-override"),
    ("invalid-mutable-override", "incompatible-mutable-override"),
    (
        "invalid-property-type-override",
        "incompatible-property-override",
    ),
    ("invalid-return-type", "invalid-explicit-return"),
    ("unresolved-attribute", "missing-attribute"),
    ("unresolved-import", "import-not-found"),
    ("unsound-return-statement", "unsound-return"),
];

/// Opt-in `ty` rules too noisy to enable project-wide; scope them under `[[tool.ty.overrides]]`.
const NOISY_OPT_IN_RULES: [&str; 6] = [
    "possibly-missing-attribute",
    "dynamic-function-decorator-return",
    "missing-override-decorator",
    "division-by-zero",
    "possibly-missing-import",
    "invalid-legacy-positional-parameter",
];

/// Representative stub paths at the root and nested depths used to evaluate override precedence.
const STUB_PROBE_PATHS: [&str; 3] = ["stub.pyi", "pkg/stub.pyi", "pkg/sub/stub.pyi"];

/// Waiver identifier for a real bare `# type: ignore` comment token (Ruff `PGH003`).
const BARE_TYPE_IGNORE_WAIVER: &str = "ruff:PGH003";

/// Waiver identifier for `[tool.ty]` tables embedded in PEP 723 `# /// script` metadata.
const EMBEDDED_SCRIPT_CONFIG_WAIVER: &str = "ty:embedded-script-config";

/// Waiver identifier for the `ty>=1.1.0` floor in `[dependency-groups].dev`.
const DEV_FLOOR_WAIVER: &str = "ty:dev-floor";

/// Waiver identifier for the banned `unittest.mock` import scan.
const MOCK_IMPORT_WAIVER: &str = "ruff:banned-api:unittest.mock";

/// The unscoped waiver identifiers that may waive project-wide `ty` settings.
fn unscoped_waiver_ids(waivers: &[Waiver]) -> BTreeSet<String> {
    waivers
        .iter()
        .filter(|w| w.files.is_empty())
        .map(|w| w.id.clone())
        .collect()
}

pub(super) fn plan_ty(
    root: &Path,
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &[Waiver],
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
) -> Result<()> {
    if root.join("ty.toml").is_file() {
        conflicts.push(DoctorConflict {
            file: PathBuf::from("ty.toml"),
            message: "`ty.toml` shadows `[tool.ty]` in `pyproject.toml`; consolidate into `pyproject.toml`"
                .to_owned(),
            severity: DriftSeverity::Blocking,
        });
    }

    let ids = unscoped_waiver_ids(waivers);
    let ty = &spec.ty;
    set_bool_key(
        doc,
        &["tool", "ty", "terminal"],
        "error-on-warning",
        bool_target!(ty.error_on_warning),
        "ty",
        "ty:terminal.error-on-warning",
        PolicyTier::StrictCore,
        &ids,
        changes,
    )?;
    set_bool_key(
        doc,
        &["tool", "ty", "analysis"],
        "respect-type-ignore-comments",
        bool_target!(ty.respect_type_ignore_comments),
        "ty",
        "ty:analysis.respect-type-ignore-comments",
        PolicyTier::StrictCore,
        &ids,
        changes,
    )?;

    match ty.project_manager_project {
        Some(ref project) => set_str_key(
            doc,
            &["tool", "ty", "project-manager"],
            "project",
            project,
            "ty",
            "ty:project-manager.project",
            PolicyTier::StrictCore,
            &ids,
            changes,
        )?,
        None => drop_stale_project_manager_project(doc, &ids, changes),
    }
    plan_ty_overlay_settings(doc, spec, &ids, changes)?;

    for (rule, level) in &ty.rules {
        let id = format!("ty:{rule}");
        set_str_key(
            doc,
            &["tool", "ty", "rules"],
            rule,
            level,
            "ty",
            &id,
            PolicyTier::StrictCore,
            &ids,
            changes,
        )?;
    }
    reject_unsupported_rules(doc, waivers, conflicts);

    plan_ty_overrides(doc, spec, &ids, changes)?;
    if !spec.packaging.tool_only_pyproject {
        plan_ty_dev_floor(doc, waivers, changes, conflicts);
    }
    Ok(())
}

/// Removes `tool.ty.project-manager.project` when the composed spec selects only `script`.
///
/// A tool-only `pep723-script` pyproject has no project for `uv` to sync, so `ty 1.1.0` emits
/// `warning[project-manager]` whenever `project = "uv"` remains.
fn drop_stale_project_manager_project(
    doc: &mut DocumentMut,
    ids: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) {
    let Some(current) = nested_table(doc.as_table(), &["tool", "ty", "project-manager"])
        .and_then(|table| table.get("project"))
        .map(item_display)
    else {
        return;
    };
    let id = "ty:project-manager.project";
    let severity = severity_for(id, PolicyTier::ComposableOverlay, ids);
    if severity != DriftSeverity::Waived
        && let Some(table) = doc
            .get_mut("tool")
            .and_then(Item::as_table_like_mut)
            .and_then(|tool| tool.get_mut("ty"))
            .and_then(Item::as_table_like_mut)
            .and_then(|ty| ty.get_mut("project-manager"))
            .and_then(Item::as_table_like_mut)
    {
        table.remove("project");
    }
    changes.push(DoctorChange {
        id: id.to_owned(),
        tool: "ty",
        tier: PolicyTier::ComposableOverlay,
        severity,
        path: "tool.ty.project-manager.project".to_owned(),
        old: current,
        new: "<absent>".to_owned(),
        reason: "PEP 723 script projects select only `tool.ty.project-manager.script`; a stale `project` makes ty emit `warning[project-manager]`.".to_owned(),
    });
}

fn plan_ty_overlay_settings(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    ids: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let ty = &spec.ty;
    if let Some(ref script) = ty.project_manager_script {
        set_str_key(
            doc,
            &["tool", "ty", "project-manager"],
            "script",
            script,
            "ty",
            "ty:project-manager.script",
            PolicyTier::ComposableOverlay,
            ids,
            changes,
        )?;
    }
    if let Some(ref rti) = ty.return_type_inference {
        set_str_key(
            doc,
            &["tool", "ty", "analysis"],
            "return-type-inference",
            rti,
            "ty",
            "ty:analysis.return-type-inference",
            PolicyTier::ComposableOverlay,
            ids,
            changes,
        )?;
    }
    if let Some(sgn) = ty.strict_generic_narrowing {
        set_bool_key(
            doc,
            &["tool", "ty", "analysis"],
            "strict-generic-narrowing",
            bool_target!(sgn),
            "ty",
            "ty:analysis.strict-generic-narrowing",
            PolicyTier::ComposableOverlay,
            ids,
            changes,
        )?;
    }
    if let Some(ses) = ty.strict_equality_semantics {
        set_bool_key(
            doc,
            &["tool", "ty", "analysis"],
            "strict-equality-semantics",
            bool_target!(ses),
            "ty",
            "ty:analysis.strict-equality-semantics",
            PolicyTier::ComposableOverlay,
            ids,
            changes,
        )?;
    }
    let user_baseline = nested_table(doc.as_table(), &["tool", "ty"])
        .and_then(|table| table.get("baseline"))
        .and_then(Item::as_str)
        .is_some_and(|path| !path.trim().is_empty());
    if let Some(ref baseline) = ty.baseline
        && !user_baseline
    {
        set_str_key(
            doc,
            &["tool", "ty"],
            "baseline",
            baseline,
            "ty",
            "ty:baseline",
            PolicyTier::ComposableOverlay,
            ids,
            changes,
        )?;
    }
    Ok(())
}

/// Blocks renamed, unknown, and globally enabled noisy rules under `[tool.ty.rules]` without translating them.
fn reject_unsupported_rules(
    doc: &DocumentMut,
    waivers: &[Waiver],
    conflicts: &mut Vec<DoctorConflict>,
) {
    let Some(rules) = nested_table(doc.as_table(), &["tool", "ty", "rules"]) else {
        return;
    };
    for (rule, item) in rules.iter() {
        let level = item.as_str().unwrap_or_default();
        let (kind, message) = if let Some((_, current)) =
            RENAMED_TY_RULES.iter().find(|(old, _)| *old == rule)
        {
            (
                "ty:renamed-rule",
                format!(
                    "ty:renamed-rule: `[tool.ty.rules].{rule}` was renamed to `{current}` in ty {TY_RELEASE}; rename the key by hand"
                ),
            )
        } else if !TY_RULES.contains(&rule) {
            (
                "ty:unknown-rule",
                format!(
                    "ty:unknown-rule: `[tool.ty.rules].{rule}` is not a ty {TY_RELEASE} rule; fix or remove the key by hand"
                ),
            )
        } else if NOISY_OPT_IN_RULES.contains(&rule) && matches!(level, "warn" | "error") {
            (
                "ty:noisy-global-rule",
                format!(
                    "ty:noisy-global-rule: `[tool.ty.rules].{rule} = \"{level}\"` enables a noisy opt-in rule for the whole project; set it to \"ignore\" or scope it under [[tool.ty.overrides]]"
                ),
            )
        } else {
            continue;
        };
        let id = format!("{kind}:{rule}");
        conflicts.push(DoctorConflict {
            file: PathBuf::from("pyproject.toml"),
            message,
            severity: severity_for_path(&id, None, PolicyTier::StrictCore, waivers),
        });
    }
}

/// Restores each required override whose effective last-wins value drifted on representative stub paths.
fn plan_ty_overrides(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    ids: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    for expected in &spec.ty.overrides {
        let Some(drift) = override_drift(doc, expected) else {
            continue;
        };
        let id = format!("ty:override:{}", expected.include.join(","));
        let severity = severity_for(&id, PolicyTier::StrictCore, ids);
        if severity != DriftSeverity::Waived {
            restore_override_last(doc, expected)?;
        }
        changes.push(DoctorChange {
            id,
            tool: "ty",
            tier: PolicyTier::StrictCore,
            severity,
            path: "tool.ty.overrides".to_owned(),
            old: drift,
            new: expected.include.join(", "),
            reason: "Ensure the Ruff-vs-ty stub ownership override is the effective last match (ty applies the last matching override).".to_owned(),
        });
    }
    Ok(())
}

/// The first representative path whose effective (last matching override wins) level differs from `expected`.
fn override_drift(doc: &DocumentMut, expected: &TyOverride) -> Option<String> {
    let overrides = nested_table(doc.as_table(), &["tool", "ty"])
        .and_then(|ty| ty.get("overrides"))
        .and_then(Item::as_array_of_tables);
    let top_rules = nested_table(doc.as_table(), &["tool", "ty", "rules"]);
    let probes: Vec<String> = STUB_PROBE_PATHS
        .iter()
        .map(|path| (*path).to_owned())
        .chain(
            expected
                .include
                .iter()
                .map(|pattern| include_probe_path(pattern)),
        )
        .filter(|path| expected.include.iter().any(|p| ty_glob_matches(p, path)))
        .collect();
    for path in &probes {
        for (rule, level) in &expected.rules {
            let mut effective = top_rules
                .and_then(|rules| rules.get(rule))
                .and_then(Item::as_str);
            for table in overrides.iter().flat_map(|aot| aot.iter()) {
                if !override_matches(table, path) {
                    continue;
                }
                if let Some(value) = table
                    .get("rules")
                    .and_then(Item::as_table_like)
                    .and_then(|rules| rules.get(rule))
                    .and_then(Item::as_str)
                {
                    effective = Some(value);
                }
            }
            if effective != Some(level.as_str()) {
                return Some(format!(
                    "{path}: effective {rule} = {}",
                    effective.unwrap_or("<default>")
                ));
            }
        }
    }
    None
}

/// One concrete repo-relative file path that the ty include glob `pattern` selects.
fn include_probe_path(pattern: &str) -> String {
    let concrete = pattern
        .trim_start_matches("./")
        .trim_end_matches('/')
        .replace("**", "probe")
        .replace(['*', '?'], "probe");
    if Path::new(&concrete)
        .extension()
        .is_some_and(|ext| ext == "py" || ext == "pyi")
    {
        concrete
    } else {
        format!("{concrete}/probe.py")
    }
}

fn string_list(item: Option<&Item>) -> Vec<&str> {
    item.and_then(Item::as_array)
        .map(|array| array.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// Whether one `[[tool.ty.overrides]]` entry applies to the repo-relative `path`.
fn override_matches(table: &Table, path: &str) -> bool {
    let included = table.get("include").is_none()
        || string_list(table.get("include"))
            .iter()
            .any(|pattern| ty_glob_matches(pattern, path));
    included
        && !string_list(table.get("exclude"))
            .iter()
            .any(|pattern| ty_glob_matches(pattern, path))
}

/// Matches a ty include/exclude glob against `path` or any ancestor directory (`*` never crosses `/`).
fn ty_glob_matches(pattern: &str, path: &str) -> bool {
    let pattern = pattern.trim_start_matches("./").trim_end_matches('/');
    let Ok(glob) = GlobBuilder::new(pattern).literal_separator(true).build() else {
        return false;
    };
    let matcher = glob.compile_matcher();
    let mut candidate = path;
    loop {
        if matcher.is_match(candidate) {
            return true;
        }
        match candidate.rfind('/') {
            Some(cut) => candidate = &candidate[..cut],
            None => return false,
        }
    }
}

fn is_canonical_override(table: &Table, expected: &TyOverride) -> bool {
    let rules_equal = table
        .get("rules")
        .and_then(Item::as_table_like)
        .is_some_and(|rules| {
            rules.len() == expected.rules.len()
                && expected
                    .rules
                    .iter()
                    .all(|(k, v)| rules.get(k).and_then(Item::as_str) == Some(v.as_str()))
        });
    table.len() == 2 && string_list(table.get("include")) == expected.include && rules_equal
}

/// Moves the canonical override to the end of `[[tool.ty.overrides]]`, leaving every other entry and its order intact.
fn restore_override_last(doc: &mut DocumentMut, expected: &TyOverride) -> Result<()> {
    let ty_table = ensure_path(doc.as_table_mut(), &["tool", "ty"])?;
    if !ty_table.contains_key("overrides") {
        ty_table.insert("overrides", Item::ArrayOfTables(ArrayOfTables::new()));
    }
    let Some(aot) = ty_table
        .get_mut("overrides")
        .and_then(Item::as_array_of_tables_mut)
    else {
        anyhow::bail!("expected `tool.ty.overrides` to be an array of tables");
    };
    aot.retain(|table| !is_canonical_override(table, expected));
    let mut entry = Table::new();
    let mut include = Array::new();
    for pattern in &expected.include {
        include.push(pattern.as_str());
    }
    entry.insert("include", toml_edit::value(include));
    let mut rules = InlineTable::new();
    for (rule, level) in &expected.rules {
        rules.insert(rule, Value::from(level.as_str()));
    }
    entry.insert("rules", Item::Value(Value::InlineTable(rules)));
    aot.push(entry);
    Ok(())
}

/// One PEP 440 version-specifier operator over release segments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpecifierOp {
    Equal,
    EqualPrefix,
    NotEqual,
    NotEqualPrefix,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Compatible,
}

/// One parsed clause such as `>=1.1.0` or `==0.0.*`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct VersionSpecifier {
    op: SpecifierOp,
    release: Vec<u64>,
    text: String,
}

/// One `ty` requirement string found in `[dependency-groups].dev`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TyRequirement {
    index: usize,
    raw: String,
    head: String,
    specifiers: Option<Vec<VersionSpecifier>>,
    marker: Option<String>,
}

/// How one `ty` requirement relates to the `ty>=1.1.0` floor.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FloorVerdict {
    Satisfied,
    Tighten(String),
    Contradictory,
    BelowFloor,
    AdmitsBelowFloor,
    Unevaluable,
}

fn normalized_name(name: &str) -> String {
    name.to_ascii_lowercase().replace(['_', '.'], "-")
}

/// Parses one PEP 508 requirement, returning `None` unless it names the `ty` distribution.
fn parse_ty_requirement(index: usize, raw: &str) -> Option<TyRequirement> {
    let text = raw.trim();
    let name_end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .unwrap_or(text.len());
    if normalized_name(&text[..name_end]) != "ty" {
        return None;
    }
    let mut head = text[..name_end].to_owned();
    let mut rest = text[name_end..].trim_start();
    let mut parsable = true;
    if rest.starts_with('[') {
        if let Some(close) = rest.find(']') {
            head.push_str(&rest[..=close]);
            rest = rest[close + 1..].trim_start();
        } else {
            parsable = false;
        }
    }
    let (spec_text, marker) = match rest.split_once(';') {
        Some((spec, marker)) => (spec.trim(), Some(marker.trim().to_owned())),
        None => (rest.trim(), None),
    };
    let spec_text = spec_text
        .strip_prefix('(')
        .and_then(|inner| inner.strip_suffix(')'))
        .unwrap_or(spec_text)
        .trim();
    let specifiers = if !parsable || spec_text.starts_with('@') {
        None
    } else if spec_text.is_empty() {
        Some(Vec::new())
    } else {
        spec_text.split(',').map(parse_specifier).collect()
    };
    Some(TyRequirement {
        index,
        raw: raw.to_owned(),
        head,
        specifiers,
        marker,
    })
}

fn parse_specifier(clause: &str) -> Option<VersionSpecifier> {
    let clause = clause.trim();
    let (op_text, version) = ["===", "~=", "==", "!=", "<=", ">=", "<", ">"]
        .iter()
        .find_map(|op| clause.strip_prefix(op).map(|v| (*op, v.trim())))?;
    let (version, wildcard) = match version.strip_suffix(".*") {
        Some(prefix) => (prefix, true),
        None => (version, false),
    };
    let release = version
        .split('.')
        .map(|part| part.parse::<u64>().ok())
        .collect::<Option<Vec<u64>>>()?;
    let op = match (op_text, wildcard) {
        ("==" | "===", false) => SpecifierOp::Equal,
        ("==", true) => SpecifierOp::EqualPrefix,
        ("!=", false) => SpecifierOp::NotEqual,
        ("!=", true) => SpecifierOp::NotEqualPrefix,
        ("<", false) => SpecifierOp::Less,
        ("<=", false) => SpecifierOp::LessEqual,
        (">", false) => SpecifierOp::Greater,
        (">=", false) => SpecifierOp::GreaterEqual,
        ("~=", false) if release.len() >= 2 => SpecifierOp::Compatible,
        _ => return None,
    };
    Some(VersionSpecifier {
        op,
        release,
        text: clause.to_owned(),
    })
}

fn release_of(version: &str) -> Vec<u64> {
    version
        .split('.')
        .filter_map(|part| part.parse::<u64>().ok())
        .collect()
}

fn compare_release(left: &[u64], right: &[u64]) -> Ordering {
    (0..left.len().max(right.len()))
        .map(|i| {
            left.get(i)
                .copied()
                .unwrap_or(0)
                .cmp(&right.get(i).copied().unwrap_or(0))
        })
        .find(|ordering| ordering.is_ne())
        .unwrap_or(Ordering::Equal)
}

fn has_release_prefix(version: &[u64], prefix: &[u64]) -> bool {
    prefix
        .iter()
        .enumerate()
        .all(|(i, segment)| version.get(i).copied().unwrap_or(0) == *segment)
}

fn admits(specifier: &VersionSpecifier, version: &[u64]) -> bool {
    let ordering = compare_release(version, &specifier.release);
    match specifier.op {
        SpecifierOp::Equal => ordering.is_eq(),
        SpecifierOp::NotEqual => ordering.is_ne(),
        SpecifierOp::EqualPrefix => has_release_prefix(version, &specifier.release),
        SpecifierOp::NotEqualPrefix => !has_release_prefix(version, &specifier.release),
        SpecifierOp::Less => ordering.is_lt(),
        SpecifierOp::LessEqual => ordering.is_le(),
        SpecifierOp::Greater => ordering.is_gt(),
        SpecifierOp::GreaterEqual => ordering.is_ge(),
        SpecifierOp::Compatible => {
            let stem = &specifier.release[..specifier.release.len() - 1];
            ordering.is_ge() && has_release_prefix(version, stem)
        }
    }
}

fn bumped(release: &[u64]) -> Vec<u64> {
    let mut next = release.to_vec();
    if let Some(last) = next.last_mut() {
        *last = last.saturating_add(1);
    }
    next
}

/// Every interval edge of the specifier set, plus points just below and just above each edge.
fn candidate_versions(specifiers: &[VersionSpecifier], floor: &[u64]) -> Vec<Vec<u64>> {
    let mut edges = vec![floor.to_vec(), vec![0]];
    for specifier in specifiers {
        edges.push(specifier.release.clone());
        edges.push(bumped(&specifier.release));
        if specifier.op == SpecifierOp::Compatible {
            edges.push(bumped(&specifier.release[..specifier.release.len() - 1]));
        }
    }
    let mut candidates = vec![vec![1_000_000]];
    for edge in edges {
        let mut above = edge.clone();
        above.extend([0, 0, 0, 0, 1]);
        candidates.push(above);
        if let Some(cut) = edge.iter().rposition(|segment| *segment > 0) {
            let mut below = edge[..=cut].to_vec();
            below[cut] -= 1;
            below.extend([999_999, 999_999, 999_999, 999_999, 999_999]);
            candidates.push(below);
        }
        candidates.push(edge);
    }
    candidates
}

fn floor_verdict(specifiers: &[VersionSpecifier]) -> FloorVerdict {
    let floor = release_of(TY_RELEASE);
    let admitted: Vec<Vec<u64>> = candidate_versions(specifiers, &floor)
        .into_iter()
        .filter(|version| specifiers.iter().all(|s| admits(s, version)))
        .collect();
    if admitted.is_empty() {
        return FloorVerdict::Contradictory;
    }
    if !admitted.iter().any(|v| compare_release(v, &floor).is_ge()) {
        return FloorVerdict::BelowFloor;
    }
    if !admitted.iter().any(|v| compare_release(v, &floor).is_lt()) {
        return FloorVerdict::Satisfied;
    }
    let only_ranges = specifiers.iter().all(|s| {
        matches!(
            s.op,
            SpecifierOp::Less
                | SpecifierOp::LessEqual
                | SpecifierOp::Greater
                | SpecifierOp::GreaterEqual
                | SpecifierOp::NotEqual
        )
    });
    if !only_ranges {
        return FloorVerdict::AdmitsBelowFloor;
    }
    let mut clauses = vec![format!(">={TY_RELEASE}")];
    clauses.extend(
        specifiers
            .iter()
            .filter(|s| {
                !matches!(s.op, SpecifierOp::Greater | SpecifierOp::GreaterEqual)
                    || compare_release(&s.release, &floor).is_ge()
            })
            .map(|s| s.text.replace(' ', "")),
    );
    FloorVerdict::Tighten(clauses.join(","))
}

/// Whether two conditional markers are exact complements, such as `sys_platform == 'win32'` and `sys_platform != 'win32'`.
fn markers_cover_every_environment(markers: &[String]) -> bool {
    let simple: Vec<(String, &str, String)> = markers
        .iter()
        .filter(|marker| !marker.contains(" and ") && !marker.contains(" or "))
        .filter_map(|marker| {
            ["!=", "=="].iter().find_map(|op| {
                marker.split_once(op).map(|(left, right)| {
                    (
                        left.trim().to_owned(),
                        *op,
                        right.trim().trim_matches(['\'', '"']).to_owned(),
                    )
                })
            })
        })
        .collect();
    simple.iter().any(|(var, op, value)| {
        *op == "=="
            && simple
                .iter()
                .any(|(v, o, val)| v == var && *o == "!=" && val == value)
    })
}

fn ty_dev_requirements(doc: &DocumentMut) -> Vec<TyRequirement> {
    nested_table(doc.as_table(), &["dependency-groups"])
        .and_then(|groups| groups.get("dev"))
        .and_then(Item::as_array)
        .map(|array| {
            array
                .iter()
                .enumerate()
                .filter_map(|(index, value)| parse_ty_requirement(index, value.as_str()?))
                .collect()
        })
        .unwrap_or_default()
}

/// Enforces `ty>=1.1.0` in `[dependency-groups].dev` with PEP 508 version-set semantics.
///
/// Bare or weakly bounded range requirements tighten to the floor, stricter satisfiable bounds stay
/// untouched, and pins below the floor, empty ranges, or marker-only coverage block without widening.
fn plan_ty_dev_floor(
    doc: &mut DocumentMut,
    waivers: &[Waiver],
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
) {
    let requirements = ty_dev_requirements(doc);
    if requirements.is_empty() {
        return;
    }
    let severity = severity_for_path(DEV_FLOOR_WAIVER, None, PolicyTier::StrictCore, waivers);
    let mut markers = Vec::new();
    let mut unconditional = false;
    for requirement in &requirements {
        match requirement.marker {
            Some(ref marker) => markers.push(marker.clone()),
            None => unconditional = true,
        }
        let verdict = requirement
            .specifiers
            .as_deref()
            .map_or(FloorVerdict::Unevaluable, floor_verdict);
        let problem = match verdict {
            FloorVerdict::Satisfied => continue,
            FloorVerdict::Tighten(clauses) => {
                let marker = requirement
                    .marker
                    .as_ref()
                    .map(|m| format!("; {m}"))
                    .unwrap_or_default();
                let tightened = format!("{}{clauses}{marker}", requirement.head);
                if severity != DriftSeverity::Waived
                    && let Some(array) = doc
                        .get_mut("dependency-groups")
                        .and_then(Item::as_table_like_mut)
                        .and_then(|groups| groups.get_mut("dev"))
                        .and_then(Item::as_array_mut)
                {
                    array.replace(requirement.index, tightened.as_str());
                }
                changes.push(DoctorChange {
                    id: DEV_FLOOR_WAIVER.to_owned(),
                    tool: "ty",
                    tier: PolicyTier::StrictCore,
                    severity,
                    path: "dependency-groups.dev".to_owned(),
                    old: requirement.raw.clone(),
                    new: tightened,
                    reason: format!("Raise the `ty` dev requirement to the ty {TY_RELEASE} floor without widening it."),
                });
                continue;
            }
            FloorVerdict::Contradictory => "admits no ty version at all",
            FloorVerdict::BelowFloor => "admits no ty version at or above the floor",
            FloorVerdict::AdmitsBelowFloor => "admits ty versions below the floor",
            FloorVerdict::Unevaluable => "cannot be evaluated as a PEP 508 version set",
        };
        conflicts.push(DoctorConflict {
            file: PathBuf::from("pyproject.toml"),
            message: format!(
                "{DEV_FLOOR_WAIVER}: `[dependency-groups].dev` entry `{}` {problem} (`ty>={TY_RELEASE}` required); fix it by hand",
                requirement.raw
            ),
            severity,
        });
    }
    if !unconditional && !markers_cover_every_environment(&markers) {
        conflicts.push(DoctorConflict {
            file: PathBuf::from("pyproject.toml"),
            message: format!(
                "{DEV_FLOOR_WAIVER}: `[dependency-groups].dev` declares `ty` only under markers [{}], leaving other environments without `ty>={TY_RELEASE}`; fix it by hand",
                markers.join(" | ")
            ),
            severity,
        });
    }
}

pub(super) fn scan_python_sources(
    root: &Path,
    waivers: &[Waiver],
    conflicts: &mut Vec<DoctorConflict>,
) -> Result<()> {
    let files = crate::source::python_files(std::slice::from_ref(&root.to_path_buf()))?;
    for path in files {
        let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        if rel
            .components()
            .next()
            .and_then(|c| c.as_os_str().to_str())
            .is_some_and(|first| {
                matches!(first, "samples" | "rule-tests" | "rule-tests-statements")
            })
        {
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        let rel_text = rel.to_string_lossy().replace('\\', "/");
        scan_comment_tokens(&rel, &rel_text, &content, waivers, conflicts);
        for (idx, line) in content.lines().enumerate() {
            if super::ruff::has_banned_mock_import(line) {
                conflicts.push(DoctorConflict {
                    file: rel.clone(),
                    message: format!(
                        "{rel_text}:{}: forbidden mock import violates strict test policy",
                        idx + 1
                    ),
                    severity: severity_for_path(
                        MOCK_IMPORT_WAIVER,
                        Some(&rel_text),
                        PolicyTier::StrictCore,
                        waivers,
                    ),
                });
            }
        }
    }
    Ok(())
}

/// Scans real Python `comment` tokens for bare `# type: ignore` and PEP 723 `[tool.ty]` metadata.
///
/// String literals never yield `comment` nodes, so text inside single- or triple-quoted strings
/// stays clean while a real trailing comment after a string on the same line is still found.
fn scan_comment_tokens(
    rel: &Path,
    rel_text: &str,
    content: &str,
    waivers: &[Waiver],
    conflicts: &mut Vec<DoctorConflict>,
) {
    let may_ignore = content.contains("ignore");
    let may_script = content.contains("# /// script");
    if !may_ignore && !may_script {
        return;
    }
    let tree = crate::syntax::parse(content);
    let mut line_comments = BTreeSet::new();
    for node in tree.root().dfs().filter(|node| node.kind() == "comment") {
        let (line, column) = node.start_pos().byte_point();
        if column == 0 {
            line_comments.insert(line);
        }
        if may_ignore && is_bare_type_ignore(&node.text()) {
            conflicts.push(DoctorConflict {
                file: rel.to_path_buf(),
                message: format!(
                    "{rel_text}:{}: bare `# type: ignore` violates strict typing policy ({BARE_TYPE_IGNORE_WAIVER})",
                    line + 1
                ),
                severity: severity_for_path(
                    BARE_TYPE_IGNORE_WAIVER,
                    Some(rel_text),
                    PolicyTier::StrictCore,
                    waivers,
                ),
            });
        }
    }
    if may_script && let Some(line) = embedded_ty_script_config(content, &line_comments) {
        conflicts.push(DoctorConflict {
            file: rel.to_path_buf(),
            message: format!(
                "{EMBEDDED_SCRIPT_CONFIG_WAIVER}: {rel_text}:{line}: PEP 723 `# /// script` metadata declares `[tool.ty]`; move ty settings into pyproject.toml by hand"
            ),
            severity: severity_for_path(
                EMBEDDED_SCRIPT_CONFIG_WAIVER,
                Some(rel_text),
                PolicyTier::StrictCore,
                waivers,
            ),
        });
    }
}

/// Whether one comment token holds a bare `type: ignore` pragma without a `[code]` list.
fn is_bare_type_ignore(comment: &str) -> bool {
    comment.split('#').skip(1).any(|segment| {
        let Some(rest) = segment.trim_start().strip_prefix("type:") else {
            return false;
        };
        let Some(after) = rest.trim_start().strip_prefix("ignore") else {
            return false;
        };
        !after.starts_with('[')
            && !after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    })
}

/// The 1-based opening line of a PEP 723 `script` block whose TOML declares `[tool.ty]` or `[tool.ty.*]`.
///
/// Every block line must be a whole-line `comment` token, so look-alike text inside a string literal
/// never forms a block.
fn embedded_ty_script_config(content: &str, line_comments: &BTreeSet<usize>) -> Option<usize> {
    let lines: Vec<&str> = content.lines().collect();
    let mut idx = 0;
    while idx < lines.len() {
        if lines[idx].trim_end() != "# /// script" || !line_comments.contains(&idx) {
            idx += 1;
            continue;
        }
        let start = idx;
        let mut body = String::new();
        let mut closed = false;
        idx += 1;
        while idx < lines.len() && line_comments.contains(&idx) {
            let line = lines[idx].trim_end();
            if line == "# ///" {
                closed = true;
                break;
            }
            let Some(text) = line
                .strip_prefix("# ")
                .or_else(|| (line == "#").then_some(""))
            else {
                break;
            };
            body.push_str(text);
            body.push('\n');
            idx += 1;
        }
        if closed
            && body
                .parse::<DocumentMut>()
                .is_ok_and(|meta| nested_table(meta.as_table(), &["tool", "ty"]).is_some())
        {
            return Some(start + 1);
        }
        idx += 1;
    }
    None
}
