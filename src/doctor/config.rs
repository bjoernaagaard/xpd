//! `[tool.xpd.doctor]` configuration, overlay identifiers, and strict-core waivers.

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, TableLike, Value};

/// Dotted path to the doctor configuration table in `pyproject.toml`.
pub const TABLE: [&str; 3] = ["tool", "xpd", "doctor"];

/// Keys `xpd doctor` reads from `[tool.xpd.doctor]`.
const KNOWN_DOCTOR_KEYS: [&str; 2] = ["overlays", "waivers"];

/// Stale version keys older doctors wrote into `[tool.xpd.doctor]`; `--apply` strips them.
const STALE_VERSION_KEYS: [&str; 2] = ["schema", "revision"];

/// Composable capability overlays layered on top of the strict core.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Overlay {
    /// Default pure-Python `uv_build` backend.
    UvBuild,
    /// `hatchling` + `hatch-vcs` backend for tag versioning or build hooks.
    HatchVcs,
    /// Rust `maturin` backend (`Cargo.toml`).
    Maturin,
    /// CMake/C++ `scikit-build-core` backend (`CMakeLists.txt` or `[tool.scikit-build]`).
    ScikitBuildCore,
    /// Meson `meson-python` backend (`meson.build`).
    MesonPython,
    /// Published pure-Python PEP 561 library (`py.typed`, PEP 639 license, `ANN401` enforced).
    PureLib,
    /// Distributable CLI application (`[project.scripts]`, `T20` allowed, target environments).
    CliApp,
    /// Standalone PEP 723 `# /// script` files with tool-only `pyproject.toml`.
    Pep723Script,
    /// Production multi-stage `uv` container (`Dockerfile` + `.dockerignore`).
    Container,
    /// Strict pure-Python `ty` soundness and inference rules.
    PurePython,
    /// Scientific/numerical Python (`numpy` docstrings, `N803`/`N806`, `xpd` data stances, `ty` boundary rules).
    Scientific,
    /// Legacy gradual adoption via `ty-baseline.json`.
    LegacyBaseline,
    /// Python 3.14+ PEP 649 lazy-annotation bans.
    Py314,
    /// Profiling dependency group (`memray`, `scalene`, `viztracer`, `line-profiler`).
    Perf,
    /// Benchmarking dependency group (`pyperf`, `pytest-benchmark`, `pytest-codspeed`, `pytest-memray`).
    Bench,
}

impl Overlay {
    /// Every supported overlay in canonical declaration order.
    pub const ALL: &'static [Self] = &[
        Self::UvBuild,
        Self::HatchVcs,
        Self::Maturin,
        Self::ScikitBuildCore,
        Self::MesonPython,
        Self::PureLib,
        Self::CliApp,
        Self::Pep723Script,
        Self::Container,
        Self::PurePython,
        Self::Scientific,
        Self::LegacyBaseline,
        Self::Py314,
        Self::Perf,
        Self::Bench,
    ];

    /// Every mutually exclusive build-backend overlay.
    pub const BACKENDS: &'static [Self] = &[
        Self::UvBuild,
        Self::HatchVcs,
        Self::Maturin,
        Self::ScikitBuildCore,
        Self::MesonPython,
    ];

    /// Canonical kebab-case identifier stored in `[tool.xpd.doctor].overlays`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UvBuild => "uv-build",
            Self::HatchVcs => "hatch-vcs",
            Self::Maturin => "maturin",
            Self::ScikitBuildCore => "scikit-build-core",
            Self::MesonPython => "meson-python",
            Self::PureLib => "pure-lib",
            Self::CliApp => "cli-app",
            Self::Pep723Script => "pep723-script",
            Self::Container => "container",
            Self::PurePython => "pure-python",
            Self::Scientific => "scientific",
            Self::LegacyBaseline => "legacy-baseline",
            Self::Py314 => "py314",
            Self::Perf => "perf",
            Self::Bench => "bench",
        }
    }

    /// Whether this overlay selects a build backend.
    pub const fn is_backend(self) -> bool {
        matches!(
            self,
            Self::UvBuild
                | Self::HatchVcs
                | Self::Maturin
                | Self::ScikitBuildCore
                | Self::MesonPython
        )
    }

    /// PEP 517 `build-backend` module path for backend overlays.
    pub const fn build_backend_module(self) -> Option<&'static str> {
        match self {
            Self::UvBuild => Some("uv_build"),
            Self::HatchVcs => Some("hatchling.build"),
            Self::Maturin => Some("maturin"),
            Self::ScikitBuildCore => Some("scikit_build_core.build"),
            Self::MesonPython => Some("mesonpy"),
            _ => None,
        }
    }

    /// Default PEP 517 `build-system.requires` entry for backend overlays.
    pub const fn build_backend_requires(self) -> Option<&'static [&'static str]> {
        match self {
            Self::UvBuild => Some(&[super::spec::UV_BUILD_VERSION_SPEC]),
            Self::HatchVcs => Some(&["hatchling>=1.33.0", "hatch-vcs>=0.5.0"]),
            Self::Maturin => Some(&["maturin>=1.16,<2"]),
            Self::ScikitBuildCore => Some(&["scikit-build-core>=1.1.2"]),
            Self::MesonPython => Some(&["meson-python>=0.22.1"]),
            _ => None,
        }
    }

    /// Maps a `build-system.build-backend` value to its backend overlay, when the module alone decides it.
    ///
    /// `hatchling.build` returns `None`: static Hatchling targets `uv-build`, while Hatchling with VCS
    /// versioning, `hatch-vcs`, or build hooks targets `hatch-vcs`, so the caller must inspect the manifest.
    pub fn from_build_backend(backend: &str) -> Option<Self> {
        match backend.trim() {
            "uv_build" => Some(Self::UvBuild),
            "maturin" => Some(Self::Maturin),
            "scikit_build_core.build" => Some(Self::ScikitBuildCore),
            "mesonpy" => Some(Self::MesonPython),
            _ => None,
        }
    }
}

impl fmt::Display for Overlay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Overlay {
    type Err = anyhow::Error;

    fn from_str(raw: &str) -> Result<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|overlay| overlay.as_str() == raw)
            .with_context(|| {
                let valid: Vec<&str> = Self::ALL.iter().map(|o| o.as_str()).collect();
                format!(
                    "unknown doctor overlay `{raw}`; expected one of {}",
                    valid.join(", ")
                )
            })
    }
}

/// One explicit waiver of a strict-core rule or setting, tracked as durable debt.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Waiver {
    /// Namespaced rule or setting identifier, such as `ruff:S608`, `ty:missing-direct-dependency`, or `pytest:filterwarnings`.
    pub id: String,
    /// Mandatory non-empty rationale explaining why this strict invariant is waived.
    pub reason: String,
    /// Optional file globs scoping this waiver.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

impl Waiver {
    /// Validates that `id` and `reason` are non-empty and well-formed.
    ///
    /// # Errors
    ///
    /// Returns an error if `id` or `reason` is empty or whitespace-only.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.id.trim().is_empty(),
            "doctor waiver has an empty `id`"
        );
        ensure!(
            !self.reason.trim().is_empty(),
            "doctor waiver `{}` requires a non-empty `reason`",
            self.id
        );
        Ok(())
    }

    /// Whether this waiver covers the repo-relative `rel_path` of one finding.
    ///
    /// An unscoped waiver (`files = []`) covers every finding, including project-wide settings.
    /// A file-scoped waiver covers only a finding whose `/`-separated path matches one of its
    /// `files` globs (`*` never crosses `/`), so it never covers a project-wide finding (`None`).
    /// An invalid glob matches nothing, keeping the finding blocking.
    pub fn matches_path(&self, rel_path: Option<&str>) -> bool {
        if self.files.is_empty() {
            return true;
        }
        let Some(rel_path) = rel_path else {
            return false;
        };
        let normalized = rel_path.replace('\\', "/");
        let normalized = normalized.trim_start_matches("./");
        self.files.iter().any(|pattern| {
            globset::GlobBuilder::new(pattern.trim_start_matches("./"))
                .literal_separator(true)
                .build()
                .is_ok_and(|glob| glob.compile_matcher().is_match(normalized))
        })
    }
}

/// Project-level `[tool.xpd.doctor]` configuration parsed from `pyproject.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorConfig {
    /// Declared overlays in canonical order.
    pub overlays: BTreeSet<Overlay>,
    /// Explicit strict-core waivers recorded in `pyproject.toml`.
    pub waivers: Vec<Waiver>,
}

/// Result of parsing `[tool.xpd.doctor]` from a `pyproject.toml` document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadedConfig {
    /// Project has a valid `[tool.xpd.doctor]` table.
    Current(DoctorConfig),
    /// Project has no `[tool.xpd.doctor]` table yet.
    Absent,
}

/// Validates that a set of overlays contains no mutually exclusive combinations.
///
/// # Errors
///
/// Returns an error if conflicting backends or mutually exclusive overlays are selected.
pub fn validate_overlays(overlays: &BTreeSet<Overlay>) -> Result<()> {
    let backends: Vec<Overlay> = overlays
        .iter()
        .copied()
        .filter(|overlay| overlay.is_backend())
        .collect();
    if backends.len() > 1 {
        let names: Vec<&str> = backends.iter().map(|b| b.as_str()).collect();
        bail!(
            "conflicting build-backend overlays: {} (choose at most one)",
            names.join(", ")
        );
    }
    if overlays.contains(&Overlay::Pep723Script) && !backends.is_empty() {
        let names: Vec<&str> = backends.iter().map(|b| b.as_str()).collect();
        bail!(
            "conflicting overlays: `pep723-script` cannot be combined with build backend {}",
            names.join(", ")
        );
    }
    if overlays.contains(&Overlay::PurePython) && overlays.contains(&Overlay::Scientific) {
        bail!("conflicting typing overlays: `pure-python` and `scientific` cannot both be active");
    }
    Ok(())
}

/// Whether `[tool.xpd.doctor]` still holds a stale `schema` or `revision` key.
pub fn doctor_table_has_stale_version_keys(doc: &DocumentMut) -> bool {
    nested_table(doc.as_table(), &TABLE)
        .is_some_and(|table| STALE_VERSION_KEYS.iter().any(|key| table.contains_key(key)))
}

/// Keys in `[tool.xpd.doctor]` that are neither read by `xpd doctor` nor stale version keys.
pub fn unknown_doctor_keys(doc: &DocumentMut) -> Vec<String> {
    nested_table(doc.as_table(), &TABLE).map_or_else(Vec::new, |table| {
        table
            .iter()
            .map(|(key, _)| key)
            .filter(|key| !KNOWN_DOCTOR_KEYS.contains(key) && !STALE_VERSION_KEYS.contains(key))
            .map(str::to_owned)
            .collect()
    })
}

/// Removes stale `schema` and `revision` keys from `[tool.xpd.doctor]`, leaving other keys and comments in place.
pub fn strip_stale_version_keys(doc: &mut DocumentMut) {
    if let Some(table) = doc
        .get_mut("tool")
        .and_then(|tool| tool.get_mut("xpd"))
        .and_then(|xpd| xpd.get_mut("doctor"))
        .and_then(Item::as_table_like_mut)
    {
        for key in STALE_VERSION_KEYS {
            table.remove(key);
        }
    }
}

/// Reads `[tool.xpd.doctor]` from a parsed `DocumentMut`, validating overlays and waivers.
///
/// # Errors
///
/// Returns an error if overlay names or waiver records are invalid.
pub fn read_doctor_config(doc: &DocumentMut) -> Result<LoadedConfig> {
    let Some(table) = nested_table(doc.as_table(), &TABLE) else {
        return Ok(LoadedConfig::Absent);
    };
    let mut overlays = BTreeSet::new();
    if let Some(items) = table.get("overlays") {
        let array = items
            .as_array()
            .context("[tool.xpd.doctor].overlays must be an array of strings")?;
        for value in array {
            let raw = value
                .as_str()
                .context("[tool.xpd.doctor].overlays entries must be strings")?;
            let overlay = Overlay::from_str(raw)?;
            overlays.insert(overlay);
        }
    }
    validate_overlays(&overlays)?;
    let mut waivers = Vec::new();
    if let Some(item) = table.get("waivers") {
        if let Some(aot) = item.as_array_of_tables() {
            for entry in aot {
                waivers.push(parse_waiver_table(entry)?);
            }
        } else if let Some(array) = item.as_array() {
            for value in array {
                let inline = value
                    .as_inline_table()
                    .context("[tool.xpd.doctor].waivers entries must be tables")?;
                waivers.push(parse_waiver_inline(inline)?);
            }
        } else {
            bail!("[tool.xpd.doctor].waivers must be an array of tables");
        }
    }
    Ok(LoadedConfig::Current(DoctorConfig { overlays, waivers }))
}

/// Writes `[tool.xpd.doctor]` into `doc` in place while preserving surrounding tables and comments.
///
/// # Errors
///
/// Returns an error if overlay or waiver validation fails or a parent key is not a TOML table.
pub fn write_doctor_config(doc: &mut DocumentMut, config: &DoctorConfig) -> Result<()> {
    validate_overlays(&config.overlays)?;
    for waiver in &config.waivers {
        waiver.validate()?;
    }
    let tool_table = ensure_table(doc.as_table_mut(), "tool")?;
    let xpd_table = ensure_table(tool_table, "xpd")?;
    let doctor_table = ensure_table(xpd_table, "doctor")?;
    for key in STALE_VERSION_KEYS {
        doctor_table.remove(key);
    }
    let mut overlays_array = Array::new();
    for overlay in &config.overlays {
        overlays_array.push(overlay.as_str());
    }
    doctor_table.insert("overlays", toml_edit::value(overlays_array));
    if config.waivers.is_empty() {
        doctor_table.remove("waivers");
    } else {
        let mut aot = toml_edit::ArrayOfTables::new();
        for waiver in &config.waivers {
            let mut tbl = Table::new();
            tbl.insert("id", toml_edit::value(waiver.id.as_str()));
            if !waiver.files.is_empty() {
                let mut files = Array::new();
                for glob in &waiver.files {
                    files.push(glob.as_str());
                }
                tbl.insert("files", toml_edit::value(files));
            }
            tbl.insert("reason", toml_edit::value(waiver.reason.as_str()));
            aot.push(tbl);
        }
        doctor_table.insert("waivers", Item::ArrayOfTables(aot));
    }
    Ok(())
}

/// Looks up a nested table along `path` without mutating the document.
pub fn nested_table<'a>(root: &'a Table, path: &[&str]) -> Option<&'a dyn TableLike> {
    let mut current: &dyn TableLike = root;
    for segment in path {
        current = current.get(segment)?.as_table_like()?;
    }
    Some(current)
}

/// Ensures a sub-table exists at `key` on `parent` and returns a mutable reference to it.
///
/// # Errors
///
/// Returns an error if `key` already exists on `parent` as a non-table item.
pub fn ensure_table<'a>(parent: &'a mut Table, key: &str) -> Result<&'a mut Table> {
    if !parent.contains_key(key) {
        let mut table = Table::new();
        table.set_implicit(true);
        parent.insert(key, Item::Table(table));
    }
    parent
        .get_mut(key)
        .and_then(Item::as_table_mut)
        .with_context(|| format!("expected `{key}` to be a TOML table"))
}

fn parse_waiver_table(table: &Table) -> Result<Waiver> {
    let id = table
        .get("id")
        .and_then(Item::as_str)
        .unwrap_or_default()
        .to_owned();
    let reason = table
        .get("reason")
        .and_then(Item::as_str)
        .unwrap_or_default()
        .to_owned();
    let files = parse_waiver_files(table.get("files"))?;
    let waiver = Waiver { id, reason, files };
    waiver.validate()?;
    Ok(waiver)
}

fn parse_waiver_inline(table: &InlineTable) -> Result<Waiver> {
    let id = table
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let reason = table
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let files = match table.get("files") {
        Some(value) => {
            let array = value
                .as_array()
                .context("[tool.xpd.doctor].waivers[].files must be an array of strings")?;
            let mut out = Vec::new();
            for entry in array {
                let text = entry
                    .as_str()
                    .context("[tool.xpd.doctor].waivers[].files entries must be strings")?;
                out.push(text.to_owned());
            }
            out
        }
        None => Vec::new(),
    };
    let waiver = Waiver { id, reason, files };
    waiver.validate()?;
    Ok(waiver)
}

fn parse_waiver_files(item: Option<&Item>) -> Result<Vec<String>> {
    let Some(item) = item else {
        return Ok(Vec::new());
    };
    let array = item
        .as_array()
        .context("[tool.xpd.doctor].waivers[].files must be an array of strings")?;
    let mut files = Vec::new();
    for value in array {
        let text = value
            .as_str()
            .context("[tool.xpd.doctor].waivers[].files entries must be strings")?;
        files.push(text.to_owned());
    }
    Ok(files)
}
