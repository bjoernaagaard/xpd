//! Typed in-process MCP tools for `xpd` with JSON Schema 2020-12 input/output schemas
//! and SEP-2663 async background tasks.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use anyhow::Result;
use rmcp::ErrorData as McpError;
use rmcp::RoleServer;
use rmcp::handler::server::tool::{IntoCallToolResult, schema_for_input};
use rmcp::model::{
    CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, CreateTaskResult,
    InputRequiredResult, InputResponses, JsonObject, ListToolsResult, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::task_manager::{TaskExit, TaskManager, TaskOptions};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::audit::{AuditOptions, AuditReport, NextStepSurface};
use crate::catalog::{self, Catalog, Filters, LocalRuleLanguages};
use crate::category::Category;
use crate::check::FixMode;
use crate::cli::{MISSING_PACKAGE_POLICY, first_paragraph, run_equiv_json, run_lint_mode};
use crate::fix_plan::plan::{AnswerBundle, PlanAnswer, PlanBundle, collect_plans};
use crate::fix_plan::plan_apply::{ApplyPlanReport, apply_answers};
use crate::fix_safety::Applicability;
use crate::index::{self, CallableKind, Entry, Kind};
use crate::local_index::{IndexOptions, IndexSummary, Visibility};
use crate::map::{CodebaseMap, MapOptions};
use crate::mcp::root::{ProjectPolicy, ProjectRoot, RootResolution};
use crate::python_ast::{imports_of, resolved_call, root_name};
use crate::report::CheckReportJson;
use crate::settings::Settings;
use crate::severity::Severity;
use crate::style::Style;
use crate::syntax::{self, Node};
use crate::venv::Venv;
use crate::workflow_role::WorkflowRole;

/// Selectable diagnostic severity threshold for MCP lint and catalog tools.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum SeverityFilter {
    Error,
    Warning,
    Info,
    Hint,
}

impl From<SeverityFilter> for Severity {
    fn from(value: SeverityFilter) -> Self {
        match value {
            SeverityFilter::Error => Self::Error,
            SeverityFilter::Warning => Self::Warning,
            SeverityFilter::Info => Self::Info,
            SeverityFilter::Hint => Self::Hint,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
struct CheckInput {
    /// Files or directories inside the project root (defaults to `.`).
    #[serde(default)]
    paths: Option<Vec<String>>,
    /// Optional rule or package selectors (`pandas`, `chained-assignment`, or `pandas/chained-assignment`).
    #[serde(default)]
    rules: Option<Vec<String>>,
    /// Minimum diagnostic severity to report (`error`, `warning`, `info`, or `hint`).
    #[serde(default)]
    severity: Option<SeverityFilter>,
    /// When true, also count unsafe fixes in `fixable` without modifying files.
    #[serde(default)]
    unsafe_fixes: bool,
    /// When true and the client supports SEP-2663 tasks, run asynchronously and return a task handle.
    #[serde(default)]
    background: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct AuditInput {
    /// Files or directories inside the project root (defaults to `.`).
    #[serde(default)]
    paths: Option<Vec<String>>,
    /// Optional git commit (such as `HEAD` or `main`) to compare against for net-new regressions.
    #[serde(default)]
    since: Option<String>,
    /// Flag regression failures when `--since` detects net-new issues or errors remain.
    #[serde(default)]
    fail_on_regression: bool,
    /// Require zero errors and zero warnings; emits `next` step guidance until strict clean.
    #[serde(default = "default_true")]
    strict_clean: bool,
    /// When true and the client supports SEP-2663 tasks, run asynchronously and return a task handle.
    #[serde(default)]
    background: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct MapInput {
    /// Files or directories inside the project root (defaults to `.`).
    #[serde(default)]
    paths: Option<Vec<String>>,
    /// Line-count threshold above which modules appear in `leads.oversized` (default `500`).
    #[serde(default = "default_oversized_lines")]
    oversized_lines: usize,
    /// When true and the client supports SEP-2663 tasks, run asynchronously and return a task handle.
    #[serde(default)]
    background: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FindInput {
    /// Natural-language task query (e.g. `"grouped regression"`), or an exact symbol, rule, or recipe name.
    #[serde(default)]
    query: Option<String>,
    /// Force exact lookup of a symbol, rule, or recipe (returns full signature, members, and guarding rules).
    #[serde(default)]
    exact: bool,
    /// Filter results to one Python import name (e.g. `sklearn`, `pandas`, `scipy`).
    #[serde(default)]
    package: Option<String>,
    /// Restrict search to `symbol`, `rule`, or `recipe`.
    #[serde(default)]
    kind: Option<Kind>,
    /// Filter results by domain category (`data`, `numerics`, `statistics`, `features`, `models`, `evaluation`, `optimization`, `visualization`, `workflow`).
    #[serde(default)]
    category: Option<Category>,
    /// Filter or list symbols by canonical workflow role (e.g. `splitters`, `linear-models`, `scalers`, `forecasting`, `evaluation`).
    #[serde(default)]
    role: Option<String>,
    /// Search indexed definitions by code similarity to a Python snippet (requires sidecar code vectors).
    #[serde(default)]
    code: Option<String>,
    /// Find indexed definitions nearest in implementation to this indexed symbol name.
    #[serde(default)]
    similar_to: Option<String>,
    /// Find nearest semantic near-duplicate symbol pairs across loaded sidecar code vectors (`all` or `cross-module`).
    #[serde(default)]
    duplicates: Option<index::DuplicateScope>,
    /// Minimum score in `(0.0, 1.0]` for `duplicates` (defaults to `0.85`): the code-vector cosine, lifted when both bodies share rare NumPy/SciPy calls, equal return values or a rare recursion.
    #[serde(default)]
    min_similarity: Option<f32>,
    /// Keep `duplicates` pairs where either side is one of these dotted modules or lies below one.
    #[serde(default)]
    modules: Option<Vec<String>>,
    /// Skip this many ranked `duplicates` pairs; pass the previous response's `next_offset` to read the next page.
    #[serde(default)]
    offset: Option<usize>,
    /// Maximum results per kind (defaults to 5 symbols, 3 rules, and 3 recipes).
    #[serde(default)]
    limit: Option<usize>,
    /// Include category labels on exact lookup entries.
    #[serde(default)]
    include_categories: bool,
    /// When true and the client supports SEP-2663 tasks, run asynchronously and return a task handle.
    #[serde(default)]
    background: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct CatalogInput {
    /// When true, list only bundled rules and ignore project `sgconfig.yml` / `xpd.yml` rules.
    #[serde(default)]
    builtin: bool,
    /// Filter to specific packages or rules (`pandas`, `chained-assignment`, or `pandas/chained-assignment`).
    #[serde(default)]
    rules: Option<Vec<String>>,
    /// Filter to rules at or above this severity (`error`, `warning`, `info`, or `hint`).
    #[serde(default)]
    severity: Option<SeverityFilter>,
    /// Filter to rules matching one domain category.
    #[serde(default)]
    category: Option<Category>,
    /// Include resolved category lists on each returned rule.
    #[serde(default)]
    include_categories: bool,
    /// Include full Markdown rule documentation (`doc`). Default `false` to keep full-catalog listings compact.
    #[serde(default)]
    include_doc: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct EquivInput {
    /// Two scripts `[before, after]` inside the project root, or one script `[after]` when `since` is set. Each script must bind its output to `result`.
    scripts: Vec<String>,
    /// Git commit (such as `HEAD` or `main`) providing the before version when `scripts` has one path.
    #[serde(default)]
    since: Option<String>,
    /// Optional pandas-to-Polars migration contract JSON path inside the project root.
    #[serde(default)]
    contract: Option<String>,
    /// When true and the client supports SEP-2663 tasks, run asynchronously and return a task handle.
    #[serde(default)]
    background: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FixInput {
    /// Files or directories inside the project root (defaults to `.`).
    #[serde(default)]
    paths: Option<Vec<String>>,
    /// Optional rule or package selectors (`pandas`, `chained-assignment`, or `pandas/chained-assignment`).
    #[serde(default)]
    rules: Option<Vec<String>>,
    /// When true, apply unsafe fixes alongside safe fixes (may change edge-case behavior; never deletes files or definitions).
    #[serde(default)]
    unsafe_fixes: bool,
    /// When true and the client supports SEP-2663 tasks, run asynchronously and return a task handle.
    #[serde(default)]
    background: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct IndexInput {
    /// Local Python directory/file inside the project root, or an installed `.venv` package name to index.
    target: String,
    /// Package name written into the sidecar index (defaults to target name).
    #[serde(default)]
    package: Option<String>,
    /// Version string written into the sidecar index (defaults to `pyproject.toml` or `.dist-info`).
    #[serde(default)]
    version: Option<String>,
    /// Output directory inside the project root (defaults to `.xpd/indexes`).
    #[serde(default)]
    out: Option<String>,
    /// When true, also write companion `EmbeddingGemma` vectors next to the generated JSON index.
    #[serde(default)]
    write_vectors: bool,
    /// Override private-symbol indexing (defaults to `true` for local paths and `false` for `.venv` packages).
    #[serde(default)]
    include_private: Option<bool>,
    /// When true and the client supports SEP-2663 tasks, run asynchronously and return a task handle.
    #[serde(default)]
    background: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FixPlanInput {
    /// Python files or directories inside the project root (defaults to `.`).
    #[serde(default)]
    paths: Option<Vec<String>>,
    /// Optional rule or package selectors passed via `--rule`.
    #[serde(default)]
    rules: Option<Vec<String>>,
    /// When true and the client supports SEP-2663 tasks, run asynchronously and return a task handle.
    #[serde(default)]
    background: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FixApplyPlanInput {
    /// List of `PlanAnswer` entries filling holes returned by `fix_plan`.
    answers: Vec<PlanAnswer>,
    /// Python files or directories inside the project root (defaults to `.`).
    #[serde(default)]
    paths: Option<Vec<String>>,
    /// Optional rule or package selectors passed via `--rule`.
    #[serde(default)]
    rules: Option<Vec<String>>,
    /// When true and the client supports SEP-2663 tasks, run asynchronously and return a task handle.
    #[serde(default)]
    background: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ApiMember {
    name: String,
    #[serde(default)]
    parameters: Vec<String>,
    #[serde(default)]
    parameters_written: Vec<String>,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    property: bool,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct DiscoveryEntry {
    kind: String,
    package: String,
    name: String,
    callable: Option<CallableKind>,
    #[serde(default)]
    parameters: Vec<String>,
    #[serde(default)]
    parameters_written: Vec<String>,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    members: Vec<ApiMember>,
    #[serde(default)]
    rules: Vec<String>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
struct DiscoveryMatches {
    #[serde(default)]
    symbols: Vec<DiscoveryEntry>,
    #[serde(default)]
    rules: Vec<DiscoveryEntry>,
    #[serde(default)]
    recipes: Vec<DiscoveryEntry>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

impl DiscoveryMatches {
    fn entries(&self) -> impl Iterator<Item = &DiscoveryEntry> {
        self.symbols.iter().chain(&self.rules).chain(&self.recipes)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct DiscoveryQuestion {
    /// The task, as it was given to find.
    task: String,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct DiscoveryChoice {
    /// The selected candidate's exact name.
    name: String,
    /// Why this candidate fits the task.
    reason: String,
    /// Indexed callable symbols the code must call, including a recipe's symbols.
    symbols: Vec<String>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct Discovery {
    question: DiscoveryQuestion,
    candidates: DiscoveryMatches,
    choice: DiscoveryChoice,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct DiscoveryGateInput {
    /// The Python files or folders to check, inside the project root.
    paths: Vec<String>,
    /// The search, the entries read and the choice, as the agent recorded them.
    discovery: Discovery,
}

#[derive(Debug, Serialize, JsonSchema)]
struct Gate {
    name: String,
    stage: &'static str,
    evidence: Vec<&'static str>,
    passed: bool,
    detail: String,
}

#[derive(Debug, Serialize, JsonSchema)]
struct DiscoveryProof {
    discovery: Discovery,
    paths: Vec<String>,
    gate: Gate,
}

#[derive(Debug, Serialize, JsonSchema)]
struct FindMemberJson {
    name: String,
    parameters: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    parameters_written: Vec<String>,
    summary: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    property: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
struct FindRecipeJson {
    title: String,
    symbols: Vec<String>,
    source: String,
    code: Option<String>,
    license: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    attribution: String,
    modified: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    asks: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    commands: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct FindEntryJson {
    kind: Kind,
    package: String,
    name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    aliases: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    defined_in: Option<String>,
    callable: Option<CallableKind>,
    parameters: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    parameters_written: Vec<String>,
    summary: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    members: Vec<FindMemberJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    rules: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recipe: Option<FindRecipeJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    categories: Vec<Category>,
    #[serde(skip_serializing_if = "Option::is_none")]
    workflow_role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    installed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    installed_version: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryDetail {
    Summary,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExecutionMode {
    Sync,
    Background,
}

impl FindEntryJson {
    fn from_entry(entry: Entry, detail: EntryDetail) -> Self {
        let full = detail == EntryDetail::Full;
        let summary = if full {
            entry.summary
        } else {
            first_paragraph(&entry.summary)
        };
        let parameters_written = if full {
            entry.parameters_written
        } else {
            Vec::new()
        };
        let members = if full {
            entry
                .members
                .into_iter()
                .map(|m| FindMemberJson {
                    name: m.name,
                    parameters: m.parameters,
                    parameters_written: m.parameters_written,
                    summary: m.summary,
                    property: m.property,
                })
                .collect()
        } else {
            Vec::new()
        };
        let recipe = entry.recipe.map(|r| FindRecipeJson {
            title: r.title,
            symbols: r.symbols,
            source: r.source,
            code: r.code,
            license: r.license,
            attribution: r.attribution,
            modified: r.modified,
            asks: r.asks,
            commands: r.commands,
        });
        Self {
            kind: entry.kind,
            package: entry.package,
            name: entry.name,
            aliases: entry.aliases,
            defined_in: entry.defined_in,
            callable: entry.callable,
            parameters: entry.parameters,
            parameters_written,
            summary,
            members,
            rules: entry.rules,
            recipe,
            categories: entry.categories.into_iter().collect(),
            workflow_role: entry.workflow_role.map(|r| r.as_slug().to_owned()),
            installed: entry.installed,
            installed_version: entry.installed_version,
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
struct SimilarPairJson {
    left: FindEntryJson,
    right: FindEntryJson,
    /// The ranking score: the code-vector cosine, lifted when both bodies share rare NumPy/SciPy calls, equal return values or a rare recursion.
    similarity: f32,
    /// The plain code-vector cosine, when evidence lifted `similarity` above it.
    #[serde(skip_serializing_if = "Option::is_none")]
    code_similarity: Option<f32>,
    /// The NumPy/SciPy calls both bodies make, when they lifted `similarity`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    shared_calls: Vec<String>,
    /// Whether both return expressions agree at every seeded random point, when that lifted `similarity`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    equal_return: bool,
    /// The recursion tags both bodies carry, such as `backward:t+1:seed[-1]<-[-1]:reduce(last)`, when they lifted `similarity`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    shared_recursions: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct FindResponse {
    mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    entry: Option<FindEntryJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    symbols: Vec<FindEntryJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    rules: Vec<FindEntryJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    recipes: Vec<FindEntryJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pairs: Vec<SimilarPairJson>,
    /// For `duplicates`: how many pairs met the threshold and module filter across all pages.
    #[serde(skip_serializing_if = "Option::is_none")]
    total: Option<usize>,
    /// For `duplicates`: whether pairs remain after this page.
    #[serde(skip_serializing_if = "Option::is_none")]
    truncated: Option<bool>,
    /// For `duplicates`: the `offset` that reads the next page, when pairs remain.
    #[serde(skip_serializing_if = "Option::is_none")]
    next_offset: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    package_policy: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CatalogResponse {
    total: usize,
    rules: Vec<Value>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct EquivResponse {
    equivalent: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    comparison: Option<Value>,
}

const fn default_true() -> bool {
    true
}

const fn default_oversized_lines() -> usize {
    500
}

fn reads_annotations(title: &str) -> ToolAnnotations {
    ToolAnnotations::with_title(title)
        .read_only(true)
        .destructive(false)
        .idempotent(true)
        .open_world(false)
}

fn edits_files_annotations_with_title(title: &str) -> ToolAnnotations {
    ToolAnnotations::with_title(title)
        .read_only(false)
        .destructive(false)
        .idempotent(false)
        .open_world(false)
}

fn edits_files_annotations() -> ToolAnnotations {
    edits_files_annotations_with_title("Apply Parameterized Fix Plans")
}

fn input_schema<T: JsonSchema + 'static>() -> Arc<JsonObject> {
    schema_for_input::<T>().expect("valid MCP tool input schema")
}

fn all_tools() -> &'static [Tool] {
    static TOOLS: OnceLock<Vec<Tool>> = OnceLock::new();
    TOOLS.get_or_init(|| {
        let mut tools = lint_and_edit_tools();
        tools.extend(discovery_and_verify_tools());
        tools
    })
}

/// Builds the `tools/list` catalog with JSON Schema 2020-12 input and output schemas.
pub(crate) fn list_tools() -> ListToolsResult {
    let mut result = ListToolsResult::with_all_items(all_tools().to_vec());
    result.ttl_ms = Some(super::STATIC_CACHE_TTL_MS);
    result.cache_scope = Some(CacheScope::Public);
    result
}

/// Looks up one static tool definition by name for `ServerHandler::get_tool`.
pub(crate) fn get_tool(name: &str) -> Option<Tool> {
    all_tools().iter().find(|tool| tool.name == name).cloned()
}

fn lint_and_edit_tools() -> Vec<Tool> {
    vec![
        Tool::new(
            "check",
            "Lint Python and configured non-Python files for library habits, performance \
             antipatterns (`optimize`), test-hardening issues (`harden`), and workspace bloat \
             (`untangle`) without editing files. Returns structured diagnostics with fixability \
             and plan-kind metadata.",
            input_schema::<CheckInput>(),
        )
        .with_title("Lint Code")
        .with_output_schema::<CheckReportJson>()
        .with_annotations(reads_annotations("Lint Code")),
        Tool::new(
            "fix",
            "Apply automatic safe fixes (or unsafe fixes when `unsafe_fixes: true`) to Python and \
             configured non-Python files inside the project root. Never deletes files or \
             definitions (`untangle/orphaned-module` and `untangle/unreferenced` require \
             `fix_plan` plus `fix_apply_plan` with `confirm_delete: true`).",
            input_schema::<FixInput>(),
        )
        .with_title("Apply Automatic Fixes")
        .with_output_schema::<CheckReportJson>()
        .with_annotations(edits_files_annotations_with_title("Apply Automatic Fixes")),
        Tool::new(
            "fix_plan",
            "Extract typed-hole fix plans and RefactorBriefs with static AST and workspace \
             evidence without editing files.",
            input_schema::<FixPlanInput>(),
        )
        .with_title("Extract Parameterized Fix Plans")
        .with_output_schema::<PlanBundle>()
        .with_annotations(reads_annotations("Extract Parameterized Fix Plans")),
        Tool::new(
            "fix_apply_plan",
            "Apply answered fix plans atomically through xpd's libcst validator and rollback \
             journal. Deletion plans (`untangle/orphaned-module`, `untangle/unreferenced`) require \
             explicit `confirm_delete: true`.",
            input_schema::<FixApplyPlanInput>(),
        )
        .with_title("Apply Parameterized Fix Plans")
        .with_output_schema::<ApplyPlanReport>()
        .with_annotations(edits_files_annotations()),
        Tool::new(
            "audit",
            "Run a read-only static audit aggregating `check` diagnostics and optional `--since` \
             git regression deltas. Returns `strict_clean`, severity totals, regressions, and \
             structured `next` (`tool`, `arguments`, `then`) driving the full cleanup loop until \
             `next` is null.",
            input_schema::<AuditInput>(),
        )
        .with_title("Audit Code Health and Regressions")
        .with_output_schema::<AuditReport>()
        .with_annotations(reads_annotations("Audit Code Health and Regressions")),
    ]
}

fn discovery_and_verify_tools() -> Vec<Tool> {
    vec![
        Tool::new(
            "map",
            "Build a deterministic structural map of Python modules, resolved imports/importers, \
             entrypoints, oversized modules, orphaned modules, cycles, duplicate clones, and \
             pandas pipelines of steps (`pipelines[]`: steps with the columns each reads and \
             adds, links, and the `source` columns to read) without importing Python.",
            input_schema::<MapInput>(),
        )
        .with_title("Map Python Codebase Structure")
        .with_output_schema::<CodebaseMap>()
        .with_annotations(reads_annotations("Map Python Codebase Structure")),
        Tool::new(
            "index",
            "Index a local Python package/file (including single-underscore private definitions by \
             default; override with `include_private`) or an installed `.venv` package into a \
             schema-v2 sidecar under `.xpd/indexes/`, optionally writing companion `EmbeddingGemma` \
             text and code vectors (`write_vectors: true`) so `find` (`query`, `code`, \
             `similar_to`) and `untangle/default-argument` discover APIs and clones without \
             importing target code.",
            input_schema::<IndexInput>(),
        )
        .with_title("Index Python Package API")
        .with_output_schema::<IndexSummary>()
        .with_annotations(edits_files_annotations_with_title(
            "Index Python Package API",
        )),
        Tool::new(
            "find",
            "Search bundled and project-local (`.xpd/indexes/`) Python APIs, rules, and house-style \
             recipes by plain-language task (`query`) or workflow role (`role`), find nearest \
             definitions by code similarity (`code` snippet, `similar_to` symbol name, or \
             `duplicates` (`\"all\"` / `\"cross-module\"`) pairwise sweep over sidecar code \
             vectors), or look up an exact dotted symbol signature, members, and guarding rules \
             (`exact: true`) without importing Python.",
            input_schema::<FindInput>(),
        )
        .with_title("Find Library APIs, Rules, and Recipes")
        .with_output_schema::<FindResponse>()
        .with_annotations(reads_annotations("Find Library APIs, Rules, and Recipes")),
        Tool::new(
            "catalog",
            "List and filter bundled and project lint rules by package, rule selector, severity, \
             or category, optionally including full Markdown rule documentation.",
            input_schema::<CatalogInput>(),
        )
        .with_title("List and Filter Lint Rules")
        .with_output_schema::<CatalogResponse>()
        .with_annotations(reads_annotations("List and Filter Lint Rules")),
        Tool::new(
            "equiv",
            "Run two Python scripts (or one script against a `--since` git commit) in isolated \
             Python processes using the project's venv and prove their `result` DataFrame, Series, \
             array, or Polars contract output is equivalent.",
            input_schema::<EquivInput>(),
        )
        .with_title("Prove Refactor Equivalence")
        .with_output_schema::<EquivResponse>()
        .with_annotations(reads_annotations("Prove Refactor Equivalence")),
        Tool::new(
            "discovery_gate",
            "Read Python files and check direct imported calls in the chosen symbols' modules. \
             Resolve import aliases and verify each direct call against `find` exact signatures. \
             Require every chosen symbol to be called and every literal keyword to occur in the \
             index's parameter list. Fail on unknown names and ** arguments. Reject a keyword \
             matching a positional-only parameter if the signature has no **kwargs. Run before \
             `equiv`. Runs no project code and imports no library.",
            input_schema::<DiscoveryGateInput>(),
        )
        .with_title("Check Discovery API Calls")
        .with_output_schema::<DiscoveryProof>()
        .with_annotations(reads_annotations("Check Discovery API Calls")),
    ]
}

/// Why a `tools/call` produced no regular tool output.
enum ToolFailure {
    /// SEP-1303: returned as an `isError` tool result, so the agent can correct its arguments.
    InvalidArguments(String),
    /// Returned as a JSON-RPC error, such as `-32601` for an unknown tool.
    Protocol(McpError),
}

impl From<McpError> for ToolFailure {
    fn from(err: McpError) -> Self {
        Self::Protocol(err)
    }
}

impl IntoCallToolResult for ToolFailure {
    fn into_call_tool_result(self) -> Result<CallToolResponse, McpError> {
        match self {
            Self::InvalidArguments(detail) => {
                tool_error(&anyhow::anyhow!("xpd-mcp: validation error: {detail}"))
                    .into_call_tool_result()
            }
            Self::Protocol(err) => Err(err),
        }
    }
}

/// Runs one `tools/call` and maps its outcome to a tool result or a JSON-RPC error.
pub(crate) async fn call_tool(
    request: CallToolRequestParams,
    context: RequestContext<RoleServer>,
    policy: &ProjectPolicy,
    tasks: &Arc<TaskManager>,
) -> Result<CallToolResponse, McpError> {
    dispatch_tool(request, context, policy, tasks)
        .await
        .into_call_tool_result()
}

/// Dispatches `tools/call` with root sandboxing, in-process execution, and SEP-2663 tasks.
async fn dispatch_tool(
    request: CallToolRequestParams,
    context: RequestContext<RoleServer>,
    policy: &ProjectPolicy,
    tasks: &Arc<TaskManager>,
) -> Result<CallToolResponse, ToolFailure> {
    let args = Value::Object(request.arguments.unwrap_or_default());
    let responses = request.input_responses.as_ref();

    match request.name.as_ref() {
        "check" => {
            let input: CheckInput = parse_args(args)?;
            let root = match resolve_or_return(policy, &context, responses).await? {
                RootStep::Ready(r) => r,
                RootStep::NeedInput(res) => return Ok(CallToolResponse::InputRequired(res)),
            };
            run_check(&root, input, &context, tasks).await
        }
        "fix" => {
            let input: FixInput = parse_args(args)?;
            let root = match resolve_or_return(policy, &context, responses).await? {
                RootStep::Ready(r) => r,
                RootStep::NeedInput(res) => return Ok(CallToolResponse::InputRequired(res)),
            };
            run_fix(&root, input, &context, tasks).await
        }
        "index" => {
            let input: IndexInput = parse_args(args)?;
            let root = match resolve_or_return(policy, &context, responses).await? {
                RootStep::Ready(r) => r,
                RootStep::NeedInput(res) => return Ok(CallToolResponse::InputRequired(res)),
            };
            run_index(&root, input, &context, tasks).await
        }
        "audit" => {
            let input: AuditInput = parse_args(args)?;
            let root = match resolve_or_return(policy, &context, responses).await? {
                RootStep::Ready(r) => r,
                RootStep::NeedInput(res) => return Ok(CallToolResponse::InputRequired(res)),
            };
            run_audit(&root, input, &context, tasks).await
        }
        "map" => {
            let input: MapInput = parse_args(args)?;
            let root = match resolve_or_return(policy, &context, responses).await? {
                RootStep::Ready(r) => r,
                RootStep::NeedInput(res) => return Ok(CallToolResponse::InputRequired(res)),
            };
            run_map(&root, input, &context, tasks).await
        }
        "find" => {
            let input: FindInput = parse_args(args)?;
            let root = match resolve_or_return(policy, &context, responses).await? {
                RootStep::Ready(r) => r,
                RootStep::NeedInput(res) => return Ok(CallToolResponse::InputRequired(res)),
            };
            run_find(&root, input, &context, tasks).await
        }
        "catalog" => {
            let input: CatalogInput = parse_args(args)?;
            let root = match resolve_or_return(policy, &context, responses).await? {
                RootStep::Ready(r) => r,
                RootStep::NeedInput(res) => return Ok(CallToolResponse::InputRequired(res)),
            };
            run_catalog(&root, input).await
        }
        "equiv" => {
            let input: EquivInput = parse_args(args)?;
            let root = match resolve_or_return(policy, &context, responses).await? {
                RootStep::Ready(r) => r,
                RootStep::NeedInput(res) => return Ok(CallToolResponse::InputRequired(res)),
            };
            run_equiv(&root, input, &context, tasks).await
        }
        "fix_plan" => {
            let input: FixPlanInput = parse_args(args)?;
            let root = match resolve_or_return(policy, &context, responses).await? {
                RootStep::Ready(r) => r,
                RootStep::NeedInput(res) => return Ok(CallToolResponse::InputRequired(res)),
            };
            run_fix_plan(&root, input, &context, tasks).await
        }
        "fix_apply_plan" => {
            let input: FixApplyPlanInput = parse_args(args)?;
            let root = match resolve_or_return(policy, &context, responses).await? {
                RootStep::Ready(r) => r,
                RootStep::NeedInput(res) => return Ok(CallToolResponse::InputRequired(res)),
            };
            run_fix_apply_plan(&root, input, &context, tasks).await
        }
        "discovery_gate" => {
            let input: DiscoveryGateInput = parse_args(args)?;
            validate_discovery(&input.discovery)?;
            let root = match resolve_or_return(policy, &context, responses).await? {
                RootStep::Ready(r) => r,
                RootStep::NeedInput(res) => return Ok(CallToolResponse::InputRequired(res)),
            };
            run_discovery_gate(&root, input).await
        }
        other => Err(ToolFailure::Protocol(McpError::new(
            rmcp::model::ErrorCode::METHOD_NOT_FOUND,
            format!("xpd-mcp: unknown tool '{other}'"),
            None,
        ))),
    }
}

enum RootStep {
    Ready(ProjectRoot),
    NeedInput(InputRequiredResult),
}

async fn resolve_or_return(
    policy: &ProjectPolicy,
    context: &RequestContext<RoleServer>,
    responses: Option<&InputResponses>,
) -> Result<RootStep, McpError> {
    match policy.resolve(context, responses).await {
        Ok(RootResolution::Ready(root)) => Ok(RootStep::Ready(root)),
        Ok(RootResolution::InputRequired(req)) => Ok(RootStep::NeedInput(req)),
        Err(err) => Err(McpError::invalid_params(err.to_string(), None)),
    }
}

async fn run_blocking_or_task<T, F>(
    mode: ExecutionMode,
    status_message: &'static str,
    context: &RequestContext<RoleServer>,
    tasks: &Arc<TaskManager>,
    work: F,
) -> Result<CallToolResponse, ToolFailure>
where
    T: Serialize + Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    if mode == ExecutionMode::Background && client_supports_tasks(context) {
        let task = tasks.spawn(
            TaskOptions::new().with_status_message(status_message),
            move |task_ctx| {
                Box::pin(async move {
                    if task_ctx.is_cancel_requested() {
                        return Err(TaskExit::Cancelled);
                    }
                    let res = tokio::task::spawn_blocking(work).await.map_err(|err| {
                        TaskExit::Error(McpError::internal_error(err.to_string(), None))
                    })?;
                    result_to_tool(res).map_err(TaskExit::Error)
                })
            },
        );
        return Ok(CallToolResponse::Task(CreateTaskResult::new(task)));
    }
    let res = tokio::task::spawn_blocking(work)
        .await
        .map_err(|err| McpError::internal_error(err.to_string(), None))?;
    Ok(CallToolResponse::Complete(result_to_tool(res)?))
}

async fn run_check(
    root: &ProjectRoot,
    input: CheckInput,
    context: &RequestContext<RoleServer>,
    tasks: &Arc<TaskManager>,
) -> Result<CallToolResponse, ToolFailure> {
    let raw_paths = input.paths.unwrap_or_else(|| vec![".".to_owned()]);
    let resolved = match root.all_inside(&raw_paths) {
        Ok(paths) => paths,
        Err(err) => return Ok(CallToolResponse::Complete(tool_error(&err))),
    };
    let root_path = root.path().to_path_buf();
    let path_bufs: Vec<PathBuf> = resolved.iter().map(|rel| root_path.join(rel)).collect();
    let filters = Filters {
        rules: input.rules.unwrap_or_default(),
        severity: input.severity.map(Severity::from),
    };
    let allowed = if input.unsafe_fixes {
        Applicability::Unsafe
    } else {
        Applicability::Safe
    };
    run_blocking_or_task(
        if input.background {
            ExecutionMode::Background
        } else {
            ExecutionMode::Sync
        },
        "Running xpd check",
        context,
        tasks,
        move || {
            let (_ws, report) = run_lint_mode(
                root_path.clone(),
                None,
                &filters,
                &path_bufs,
                FixMode::Apply(None),
            )?;
            Ok(report.to_structured(allowed, &root_path))
        },
    )
    .await
}

async fn run_fix(
    root: &ProjectRoot,
    input: FixInput,
    context: &RequestContext<RoleServer>,
    tasks: &Arc<TaskManager>,
) -> Result<CallToolResponse, ToolFailure> {
    let raw_paths = input.paths.unwrap_or_else(|| vec![".".to_owned()]);
    let resolved = match root.all_inside(&raw_paths) {
        Ok(paths) => paths,
        Err(err) => return Ok(CallToolResponse::Complete(tool_error(&err))),
    };
    let root_path = root.path().to_path_buf();
    let path_bufs: Vec<PathBuf> = resolved.iter().map(|rel| root_path.join(rel)).collect();
    let filters = Filters {
        rules: input.rules.unwrap_or_default(),
        severity: None,
    };
    let allowed = if input.unsafe_fixes {
        Applicability::Unsafe
    } else {
        Applicability::Safe
    };
    run_blocking_or_task(
        if input.background {
            ExecutionMode::Background
        } else {
            ExecutionMode::Sync
        },
        "Applying xpd automatic fixes",
        context,
        tasks,
        move || {
            let (_ws, report) = run_lint_mode(
                root_path.clone(),
                None,
                &filters,
                &path_bufs,
                FixMode::Apply(Some(allowed)),
            )?;
            Ok(report.to_structured(allowed, &root_path))
        },
    )
    .await
}

async fn run_index(
    root: &ProjectRoot,
    input: IndexInput,
    context: &RequestContext<RoleServer>,
    tasks: &Arc<TaskManager>,
) -> Result<CallToolResponse, ToolFailure> {
    let target = input.target.trim().to_owned();
    if target.is_empty() {
        return Err(ToolFailure::InvalidArguments(
            "`target` must not be empty".to_owned(),
        ));
    }
    let looks_like_path = target.contains('/')
        || target.contains('\\')
        || target.starts_with('.')
        || target.contains("..")
        || root.path().join(&target).exists();
    let sanitized_target = if looks_like_path {
        match root.relative_inside(&target) {
            Ok(rel) => rel,
            Err(err) => return Ok(CallToolResponse::Complete(tool_error(&err))),
        }
    } else {
        target
    };
    let sanitized_out = match input.out.as_deref() {
        Some(raw) => match root.relative_inside(raw) {
            Ok(rel) => Some(PathBuf::from(rel)),
            Err(err) => return Ok(CallToolResponse::Complete(tool_error(&err))),
        },
        None => None,
    };
    let root_path = root.path().to_path_buf();
    let visibility = match input.include_private {
        Some(true) => Visibility::IncludePrivate,
        Some(false) => Visibility::PublicOnly,
        None => Visibility::Auto,
    };
    let options = IndexOptions {
        target: sanitized_target,
        package: input.package,
        version: input.version,
        out: sanitized_out,
        write_vectors: input.write_vectors,
        visibility,
    };
    run_blocking_or_task(
        if input.background {
            ExecutionMode::Background
        } else {
            ExecutionMode::Sync
        },
        "Indexing Python package API",
        context,
        tasks,
        move || options.run_in(&root_path),
    )
    .await
}

async fn run_audit(
    root: &ProjectRoot,
    input: AuditInput,
    context: &RequestContext<RoleServer>,
    tasks: &Arc<TaskManager>,
) -> Result<CallToolResponse, ToolFailure> {
    let raw_paths = input.paths.unwrap_or_else(|| vec![".".to_owned()]);
    let resolved = match root.all_inside(&raw_paths) {
        Ok(paths) => paths,
        Err(err) => return Ok(CallToolResponse::Complete(tool_error(&err))),
    };
    let root_path = root.path().to_path_buf();
    let options = AuditOptions {
        paths: resolved.into_iter().map(PathBuf::from).collect(),
        since: input.since,
        fail_on_regression: input.fail_on_regression,
        strict_clean: input.strict_clean,
    };
    run_blocking_or_task(
        if input.background {
            ExecutionMode::Background
        } else {
            ExecutionMode::Sync
        },
        "Running xpd audit",
        context,
        tasks,
        move || options.collect_in(&root_path, NextStepSurface::Mcp),
    )
    .await
}

async fn run_map(
    root: &ProjectRoot,
    input: MapInput,
    context: &RequestContext<RoleServer>,
    tasks: &Arc<TaskManager>,
) -> Result<CallToolResponse, ToolFailure> {
    let raw_paths = input.paths.unwrap_or_else(|| vec![".".to_owned()]);
    let resolved = match root.all_inside(&raw_paths) {
        Ok(paths) => paths,
        Err(err) => return Ok(CallToolResponse::Complete(tool_error(&err))),
    };
    let root_path = root.path().to_path_buf();
    let options = MapOptions {
        paths: resolved.into_iter().map(PathBuf::from).collect(),
        oversized_lines: input.oversized_lines,
    };
    run_blocking_or_task(
        if input.background {
            ExecutionMode::Background
        } else {
            ExecutionMode::Sync
        },
        "Building xpd structural map",
        context,
        tasks,
        move || options.collect_in(&root_path),
    )
    .await
}

async fn run_find(
    root: &ProjectRoot,
    input: FindInput,
    context: &RequestContext<RoleServer>,
    tasks: &Arc<TaskManager>,
) -> Result<CallToolResponse, ToolFailure> {
    let role = match input.role.as_deref() {
        Some(raw) => {
            if let Some(parsed) = WorkflowRole::parse(raw) {
                Some(parsed)
            } else {
                let valid: Vec<&str> = WorkflowRole::ALL.iter().map(|r| r.cli_name()).collect();
                return Err(ToolFailure::InvalidArguments(format!(
                    "unknown role '{raw}' (expected one of: {})",
                    valid.join(", ")
                )));
            }
        }
        None => None,
    };
    let has_query = input.query.as_deref().is_some_and(|q| !q.is_empty());
    let has_code = input.code.as_deref().is_some_and(|c| !c.trim().is_empty());
    let has_similar = input
        .similar_to
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    let has_duplicates = input.duplicates.is_some();
    if usize::from(has_query)
        + usize::from(has_code)
        + usize::from(has_similar)
        + usize::from(has_duplicates)
        > 1
    {
        return Err(ToolFailure::InvalidArguments(
            "provide at most one of `query`, `code`, `similar_to`, or `duplicates`".to_owned(),
        ));
    }
    if (input.min_similarity.is_some() || input.modules.is_some() || input.offset.is_some())
        && !has_duplicates
    {
        return Err(ToolFailure::InvalidArguments(
            "`min_similarity`, `modules`, and `offset` require `duplicates`".to_owned(),
        ));
    }
    if let Some(threshold) = input.min_similarity
        && !(threshold.is_finite() && threshold > 0.0 && threshold <= 1.0)
    {
        return Err(ToolFailure::InvalidArguments(
            "`min_similarity` must be a finite number in (0.0, 1.0]".to_owned(),
        ));
    }
    if (has_code || has_similar || has_duplicates)
        && (input.exact
            || input.kind.is_some()
            || input.category.is_some()
            || role.is_some()
            || input.include_categories)
    {
        return Err(ToolFailure::InvalidArguments(
            "`code`, `similar_to`, and `duplicates` cannot be combined with `exact`, `kind`, `category`, `role`, or `include_categories`".to_owned(),
        ));
    }
    if input.exact && !has_query {
        return Err(ToolFailure::InvalidArguments(
            "`exact: true` requires a non-empty `query`".to_owned(),
        ));
    }
    if input.exact
        && (input.package.is_some()
            || input.kind.is_some()
            || input.category.is_some()
            || role.is_some()
            || input.limit.is_some())
    {
        return Err(ToolFailure::InvalidArguments(
            "`exact: true` cannot be combined with `package`, `kind`, `category`, `role`, or `limit`".to_owned(),
        ));
    }
    if !has_query && !has_code && !has_similar && !has_duplicates && role.is_none() {
        return Err(ToolFailure::InvalidArguments(
            "provide `query`, `code`, `similar_to`, `duplicates`, or `role`".to_owned(),
        ));
    }
    let mode = if input.background {
        ExecutionMode::Background
    } else {
        ExecutionMode::Sync
    };
    let root_path = root.path().to_path_buf();
    run_blocking_or_task(mode, "Searching xpd indexes", context, tasks, move || {
        execute_find(&root_path, input, role)
    })
    .await
}

fn symbol_find_response(
    root: &Path,
    mode: &'static str,
    mut found: index::Matches,
) -> FindResponse {
    annotate_installed_from(root, &mut found);
    FindResponse {
        mode,
        entry: None,
        symbols: found
            .symbols
            .into_iter()
            .map(|entry| FindEntryJson::from_entry(entry, EntryDetail::Summary))
            .collect(),
        rules: Vec::new(),
        recipes: Vec::new(),
        pairs: Vec::new(),
        total: None,
        truncated: None,
        next_offset: None,
        package_policy: found.package_policy.map(str::to_owned),
    }
}

fn duplicate_find_response(
    entries: &index::Library,
    scope: index::DuplicateScope,
    query: &index::DuplicateQuery<'_>,
) -> Result<FindResponse> {
    let page = index::find_duplicate_symbols(entries, scope, query)?;
    let pairs = page
        .pairs
        .into_iter()
        .map(|pair| SimilarPairJson {
            left: FindEntryJson::from_entry(pair.left, EntryDetail::Summary),
            right: FindEntryJson::from_entry(pair.right, EntryDetail::Summary),
            similarity: pair.similarity,
            code_similarity: pair.code_similarity,
            shared_calls: pair.shared_calls,
            equal_return: pair.equal_return,
            shared_recursions: pair.shared_recursions,
        })
        .collect();
    Ok(FindResponse {
        mode: "duplicates",
        entry: None,
        symbols: Vec::new(),
        rules: Vec::new(),
        recipes: Vec::new(),
        pairs,
        total: Some(page.total),
        truncated: Some(page.truncated),
        next_offset: page.next_offset,
        package_policy: None,
    })
}

fn execute_find(root: &Path, input: FindInput, role: Option<WorkflowRole>) -> Result<FindResponse> {
    let entries = index::load_with_discovered_at(root, &[])?;
    if let Some(snippet) = input.code.as_deref().filter(|s| !s.trim().is_empty()) {
        let found = index::find_by_code(&entries, snippet, input.package.as_deref(), input.limit)?;
        return Ok(symbol_find_response(root, "code", found));
    }
    if let Some(symbol) = input.similar_to.as_deref().filter(|s| !s.trim().is_empty()) {
        let found =
            index::find_similar_symbol(&entries, symbol, input.package.as_deref(), input.limit)?;
        return Ok(symbol_find_response(root, "similar", found));
    }
    if let Some(scope) = input.duplicates {
        let modules = input.modules.unwrap_or_default();
        let query = index::DuplicateQuery {
            package: input.package.as_deref(),
            modules: &modules,
            min_similarity: input.min_similarity,
            limit: input.limit,
            offset: input.offset.unwrap_or(0),
        };
        return duplicate_find_response(&entries, scope, &query);
    }
    let try_exact = input.exact
        || (input.package.is_none()
            && input.kind.is_none()
            && input.category.is_none()
            && role.is_none()
            && input.limit.is_none()
            && input
                .query
                .as_deref()
                .is_some_and(|q| !q.is_empty() && !q.chars().any(char::is_whitespace)));
    if try_exact && let Some(name) = input.query.as_deref() {
        if let Some(mut entry) = index::api(&entries, name)? {
            entry.keywords.clear();
            if input.include_categories {
                entry.categories =
                    entries.entry_categories(&catalog::current_categories()?, &entry);
            }
            return Ok(FindResponse {
                mode: "exact",
                entry: Some(FindEntryJson::from_entry(entry, EntryDetail::Full)),
                symbols: Vec::new(),
                rules: Vec::new(),
                recipes: Vec::new(),
                pairs: Vec::new(),
                total: None,
                truncated: None,
                next_offset: None,
                package_policy: None,
            });
        }
        if input.exact {
            anyhow::bail!("no entry named {name}");
        }
    }
    let mut found = match (input.query, role) {
        (None, Some(wanted_role)) => {
            index::list_by_role(&entries, wanted_role, input.package.as_deref(), input.limit)
        }
        (Some(query), role) => {
            let policy = input
                .category
                .map(|_| catalog::current_categories())
                .transpose()?;
            index::find_with_filters(
                &entries,
                &query,
                input.package.as_deref(),
                input.kind,
                input.limit,
                policy.as_ref().zip(input.category),
                role,
            )
        }
        (None, None) => anyhow::bail!("provide `query` or `role`"),
    };
    annotate_installed_from(root, &mut found);
    let show = |wanted: Kind, group: Vec<Entry>| -> Vec<FindEntryJson> {
        if input.kind.is_none_or(|k| k == wanted) {
            group
                .into_iter()
                .map(|entry| FindEntryJson::from_entry(entry, EntryDetail::Summary))
                .collect()
        } else {
            Vec::new()
        }
    };
    Ok(FindResponse {
        mode: "search",
        entry: None,
        symbols: show(Kind::Symbol, found.symbols),
        rules: show(Kind::Rule, found.rules),
        recipes: show(Kind::Recipe, found.recipes),
        pairs: Vec::new(),
        total: None,
        truncated: None,
        next_offset: None,
        package_policy: found.package_policy.map(str::to_owned),
    })
}

fn annotate_installed_from(root: &Path, found: &mut index::Matches) {
    let Some(venv) = Venv::find_from(root) else {
        return;
    };
    let distributions = venv.distributions();
    let mut any_missing = false;
    for group in [&mut found.symbols, &mut found.rules, &mut found.recipes] {
        for entry in group {
            if matches!(entry.package.as_str(), "" | "xpd" | "python" | "local") {
                continue;
            }
            if let Some(version) = distributions.version(&entry.package) {
                entry.installed = Some(true);
                entry.installed_version = Some(version.to_string());
            } else {
                entry.installed = Some(false);
                any_missing = true;
            }
        }
    }
    if any_missing {
        found.package_policy = Some(MISSING_PACKAGE_POLICY);
    }
}

async fn run_catalog(
    root: &ProjectRoot,
    input: CatalogInput,
) -> Result<CallToolResponse, ToolFailure> {
    let root_path = root.path().to_path_buf();
    let res = tokio::task::spawn_blocking(move || execute_catalog(&root_path, input))
        .await
        .map_err(|err| McpError::internal_error(err.to_string(), None))?;
    Ok(CallToolResponse::Complete(result_to_tool(res)?))
}

fn execute_catalog(root: &Path, input: CatalogInput) -> Result<CatalogResponse> {
    let filters = Filters {
        rules: input.rules.unwrap_or_default(),
        severity: input.severity.map(Severity::from),
    };
    let catalog = if input.builtin {
        Catalog::embedded_filtered(None, Style::Default, &filters)?
    } else {
        let settings = Settings::find(root)?;
        Catalog::load_filtered(
            Catalog::config(root, None)?.as_deref(),
            None,
            settings.style,
            LocalRuleLanguages::All,
            &filters,
        )?
    };
    let project = catalog
        .project
        .as_ref()
        .map(|project| project.config.as_path());
    let policy = (input.include_categories || input.category.is_some())
        .then(|| catalog::load_categories(project))
        .transpose()?;
    let entries = catalog.entries();
    let rules: Vec<Value> = entries
        .iter()
        .filter_map(|entry| {
            let labels = policy.as_ref().map(|policy| entry.categories(policy));
            if input.category.is_some_and(|wanted| {
                !labels
                    .as_ref()
                    .is_some_and(|labels| labels.contains(&wanted))
            }) {
                return None;
            }
            let mut value = if input.include_doc {
                entry.to_json()
            } else {
                entry.to_summary_json()
            };
            if let Some(labels) = labels {
                value["categories"] = json!(labels);
            }
            Some(value)
        })
        .collect();
    Ok(CatalogResponse {
        total: rules.len(),
        rules,
    })
}

async fn run_equiv(
    root: &ProjectRoot,
    input: EquivInput,
    context: &RequestContext<RoleServer>,
    tasks: &Arc<TaskManager>,
) -> Result<CallToolResponse, ToolFailure> {
    if input.scripts.is_empty() || input.scripts.len() > 2 {
        return Err(ToolFailure::InvalidArguments(
            "`scripts` must contain 1 path (with `since`) or 2 paths".to_owned(),
        ));
    }
    let resolved_scripts = match root.all_inside(&input.scripts) {
        Ok(paths) => paths,
        Err(err) => return Ok(CallToolResponse::Complete(tool_error(&err))),
    };
    let resolved_contract = match input.contract.as_deref() {
        Some(raw) => match root.relative_inside(raw) {
            Ok(rel) => Some(rel),
            Err(err) => return Ok(CallToolResponse::Complete(tool_error(&err))),
        },
        None => None,
    };
    let root_path = root.path().to_path_buf();
    let script_paths: Vec<PathBuf> = resolved_scripts
        .into_iter()
        .map(|rel| root_path.join(rel))
        .collect();
    let contract_path = resolved_contract.map(|rel| root_path.join(rel));
    run_blocking_or_task(
        if input.background {
            ExecutionMode::Background
        } else {
            ExecutionMode::Sync
        },
        "Running xpd equiv comparison",
        context,
        tasks,
        move || {
            let raw = run_equiv_json(
                &root_path,
                &script_paths,
                input.since.as_deref(),
                contract_path.as_deref(),
            )?;
            let equivalent = raw.get("equivalent").and_then(Value::as_bool);
            let detail = raw
                .get("detail")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let status = raw
                .get("status")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let error = raw
                .get("error")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let comparison = raw.get("comparison").cloned();
            Ok(EquivResponse {
                equivalent,
                detail,
                status,
                error,
                comparison,
            })
        },
    )
    .await
}

async fn run_fix_plan(
    root: &ProjectRoot,
    input: FixPlanInput,
    context: &RequestContext<RoleServer>,
    tasks: &Arc<TaskManager>,
) -> Result<CallToolResponse, ToolFailure> {
    let raw_paths = input.paths.unwrap_or_else(|| vec![".".to_owned()]);
    let resolved = match root.all_inside(&raw_paths) {
        Ok(paths) => paths,
        Err(err) => return Ok(CallToolResponse::Complete(tool_error(&err))),
    };
    let root_path = root.path().to_path_buf();
    let path_bufs: Vec<PathBuf> = resolved.iter().map(PathBuf::from).collect();
    let filters = Filters {
        rules: input.rules.unwrap_or_default(),
        severity: None,
    };
    run_blocking_or_task(
        if input.background {
            ExecutionMode::Background
        } else {
            ExecutionMode::Sync
        },
        "Extracting xpd fix plans",
        context,
        tasks,
        move || collect_plans(&root_path, None, &filters, &path_bufs),
    )
    .await
}

async fn run_fix_apply_plan(
    root: &ProjectRoot,
    input: FixApplyPlanInput,
    context: &RequestContext<RoleServer>,
    tasks: &Arc<TaskManager>,
) -> Result<CallToolResponse, ToolFailure> {
    let raw_paths = input.paths.unwrap_or_else(|| vec![".".to_owned()]);
    let resolved = match root.all_inside(&raw_paths) {
        Ok(paths) => paths,
        Err(err) => return Ok(CallToolResponse::Complete(tool_error(&err))),
    };
    let root_path = root.path().to_path_buf();
    let path_bufs: Vec<PathBuf> = resolved.iter().map(PathBuf::from).collect();
    let filters = Filters {
        rules: input.rules.unwrap_or_default(),
        severity: None,
    };
    let bundle = AnswerBundle {
        answers: input.answers,
    };
    run_blocking_or_task(
        if input.background {
            ExecutionMode::Background
        } else {
            ExecutionMode::Sync
        },
        "Applying xpd fix plans",
        context,
        tasks,
        move || apply_answers(&root_path, None, &filters, &path_bufs, &bundle),
    )
    .await
}

fn validate_discovery(discovery: &Discovery) -> Result<(), ToolFailure> {
    if discovery.question.task.is_empty() {
        return Err(ToolFailure::InvalidArguments(
            "discovery.question.task must not be empty".to_owned(),
        ));
    }
    if discovery.choice.name.is_empty() {
        return Err(ToolFailure::InvalidArguments(
            "discovery.choice.name must not be empty".to_owned(),
        ));
    }
    if discovery.choice.reason.is_empty() {
        return Err(ToolFailure::InvalidArguments(
            "discovery.choice.reason must not be empty".to_owned(),
        ));
    }
    if discovery.choice.symbols.is_empty() {
        return Err(ToolFailure::InvalidArguments(
            "discovery.choice.symbols must contain at least one symbol".to_owned(),
        ));
    }
    Ok(())
}

async fn run_discovery_gate(
    root: &ProjectRoot,
    input: DiscoveryGateInput,
) -> Result<CallToolResponse, ToolFailure> {
    let resolved = match root.all_inside(&input.paths) {
        Ok(paths) => paths,
        Err(err) => return Ok(CallToolResponse::Complete(tool_error(&err))),
    };
    let root_path = root.path().to_path_buf();
    let res = tokio::task::spawn_blocking(move || {
        let gate = inspect_calls(&root_path, &resolved, &input.discovery)?;
        Ok::<DiscoveryProof, anyhow::Error>(DiscoveryProof {
            discovery: input.discovery,
            paths: resolved,
            gate,
        })
    })
    .await
    .map_err(|err| McpError::internal_error(err.to_string(), None))?;
    Ok(CallToolResponse::Complete(result_to_tool(res)?))
}

fn choice_problems(discovery: &Discovery) -> Vec<String> {
    let choice = &discovery.choice;
    let mut failures = Vec::new();
    let selected = discovery
        .candidates
        .entries()
        .find(|entry| entry.name == choice.name);
    if selected.is_none() {
        failures.push(format!(
            "{} is not among the recorded candidates.",
            choice.name
        ));
    }
    if let Some(entry) = selected
        && entry.kind == "symbol"
        && !choice.symbols.contains(&choice.name)
    {
        failures
            .push("The chosen symbol must be listed among the symbols the code calls.".to_owned());
    }
    failures
}

fn candidate_imports(
    root: &Node<'_>,
    modules: &BTreeSet<&str>,
    spellings: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for node in root.dfs() {
        if matches!(
            node.kind().as_ref(),
            "import_statement" | "import_from_statement"
        ) {
            for (bound, full) in imports_of(&node) {
                if modules
                    .iter()
                    .any(|m| full.starts_with(*m) || m.starts_with(&full))
                    || spellings.iter().any(|name| name.starts_with(&full))
                {
                    names.insert(bound);
                }
            }
        }
    }
    names
}

fn keyword_problems(call: &Node<'_>, entry: &Entry, place: &str) -> Vec<String> {
    let mut failures = Vec::new();
    let mut positional_only = BTreeSet::new();
    let accepts_kwargs = entry
        .parameters_written
        .iter()
        .any(|part| part.starts_with("**"));
    if !accepts_kwargs
        && let Some(end) = entry.parameters_written.iter().position(|part| part == "/")
    {
        for param in entry.parameters.iter().take(end) {
            positional_only.insert(param.as_str());
        }
    }
    let Some(arguments) = call.field("arguments") else {
        return failures;
    };
    for arg in arguments.named_children() {
        match arg.kind().as_ref() {
            "dictionary_splat" => {
                failures.push(format!(
                    "{place} {} has ** arguments whose names are unseen.",
                    entry.name
                ));
            }
            "keyword_argument" => {
                let Some(kw_node) = arg.field("name") else {
                    continue;
                };
                let kw = kw_node.text();
                if !entry.parameters.iter().any(|param| param == kw.as_ref()) {
                    failures.push(format!(
                        "{place} {} has no indexed parameter {kw}.",
                        entry.name
                    ));
                } else if positional_only.contains(kw.as_ref()) {
                    failures.push(format!(
                        "{place} {} has a positional-only parameter {kw}.",
                        entry.name
                    ));
                }
            }
            _ => {}
        }
    }
    failures
}

fn is_indexed_callable_symbol(entry: &Entry) -> bool {
    entry.kind == Kind::Symbol && !matches!(entry.callable, None | Some(CallableKind::Property))
}

fn inspect_calls(root: &Path, paths: &[String], discovery: &Discovery) -> Result<Gate> {
    let choice = &discovery.choice;
    let mut failures = choice_problems(discovery);
    let modules: BTreeSet<&str> = choice
        .symbols
        .iter()
        .filter_map(|name| name.rsplit_once('.').map(|(module, _)| module))
        .collect();
    let library = index::load_with_discovered_at(root, &[])?;
    let mut spellings = BTreeSet::new();
    for symbol in &choice.symbols {
        if let Some(entry) = index::api(&library, symbol)? {
            spellings.insert(entry.name);
            spellings.extend(entry.aliases);
        }
    }
    let mut used = BTreeSet::new();
    let mut checked: usize = 0;

    let inputs: Vec<_> = paths.iter().map(PathBuf::from).collect();
    let mut files = crate::source::files_under(root, &inputs, crate::source::is_python)?;
    files.sort();
    for file in files {
        let full_path = root.join(&file);
        let path = file.display();
        let source = match fs::read_to_string(&full_path) {
            Ok(text) => text,
            Err(err) => {
                failures.push(format!("Cannot parse {path}. {err}"));
                continue;
            }
        };
        if let Err(err) = libcst_native::parse_module(&source, None) {
            failures.push(format!("Cannot parse {path}. {err}"));
            continue;
        }
        let tree = syntax::parse(&source);
        let top = tree.root();
        let names = candidate_imports(&top, &modules, &spellings);
        for node in top.dfs() {
            if node.kind() != "call" {
                continue;
            }
            let Some(head) = node.field("function").and_then(|f| root_name(&f)) else {
                continue;
            };
            if !names.contains(&head) {
                continue;
            }
            let Some(resolved_name) = resolved_call(&node) else {
                continue;
            };
            let module = resolved_name
                .rsplit_once('.')
                .map_or(resolved_name.as_str(), |(m, _)| m);
            if !modules.contains(module) && !spellings.contains(&resolved_name) {
                continue;
            }
            let place = format!("{path}:{}", node.start_pos().line() + 1);
            let Ok(Some(entry)) = index::api(&library, &resolved_name) else {
                failures.push(format!(
                    "{place} {resolved_name} is not known to xpd find --exact."
                ));
                continue;
            };
            if !is_indexed_callable_symbol(&entry) {
                failures.push(format!(
                    "{place} {resolved_name} is not an indexed callable symbol."
                ));
                continue;
            }
            used.insert(resolved_name);
            used.insert(entry.name.clone());
            used.extend(entry.aliases.iter().cloned());
            checked += 1;
            failures.extend(keyword_problems(&node, &entry, &place));
        }
    }

    for sym in &choice.symbols {
        if !used.contains(sym.as_str()) {
            failures.push(format!("No direct imported call to {sym}."));
        }
    }

    let passed = failures.is_empty();
    let detail = if passed {
        format!(
            "Checked {checked} direct imported calls for indexed callable names and literal \
             keyword names in xpd find --exact parameter lists. No code was run."
        )
    } else {
        failures.join(" ")
    };

    Ok(Gate {
        name: "indexed-api-calls".to_owned(),
        stage: "discovery",
        evidence: vec!["api", "source"],
        passed,
        detail,
    })
}

fn client_supports_tasks(context: &RequestContext<RoleServer>) -> bool {
    context
        .client_capabilities()
        .is_some_and(|caps| caps.supports_tasks())
}

fn parse_args<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, ToolFailure> {
    serde_json::from_value(args).map_err(|err| ToolFailure::InvalidArguments(err.to_string()))
}

fn structured_ok<T: Serialize>(value: &T) -> Result<CallToolResult, McpError> {
    let json_val = serde_json::to_value(value)
        .map_err(|err| McpError::internal_error(err.to_string(), None))?;
    Ok(CallToolResult::structured(json_val))
}

fn tool_error(err: &anyhow::Error) -> CallToolResult {
    CallToolResult::structured_error(json!({ "error": err.to_string() }))
}

fn result_to_tool<T: Serialize>(res: Result<T>) -> Result<CallToolResult, McpError> {
    match res {
        Ok(val) => structured_ok(&val),
        Err(err) => Ok(tool_error(&err)),
    }
}
