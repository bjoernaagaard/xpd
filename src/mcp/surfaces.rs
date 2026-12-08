//! MCP resources, resource templates, live mtime-invalidated rule catalog cache,
//! embedded SEP-2640 skills, prompts, and argument completions for `xpd`.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use rmcp::ErrorData as McpError;
use rmcp::RoleServer;
use rmcp::model::{
    Annotations, CacheScope, CompleteRequestParams, CompleteResult, CompletionInfo,
    GetPromptRequestParams, GetPromptResult, GetSkillResult, ListPromptsResult,
    ListResourceTemplatesResult, ListResourcesResult, ListSkillsResult, Prompt, PromptArgument,
    PromptMessage, ReadResourceResult, Reference, Resource, ResourceContents, ResourceTemplate,
    Role, Skill, SkillFrontmatter, SkillResource, SkillResources,
};
use rmcp::service::RequestContext;
use serde::Deserialize;
use serde_json::Value;

use crate::catalog::{Catalog, Filters, LocalRuleLanguages};
use crate::mcp::root::{ProjectPolicy, RootResolution};
use crate::settings::Settings;
use crate::skills::{self, SkillSource};
use crate::style::Style;

pub(crate) const PRIMARY_SKILL_URI: &str = "skill://xpd/SKILL.md";
const STATIC_CACHE_TTL_MS: u64 = 3_600_000;
const DYNAMIC_CACHE_TTL_MS: u64 = 0;

const VERSION_URI: &str = "xpd://version";
const RULES_URI: &str = "xpd://rules";
const PACK_TEMPLATE: &str = "xpd://rules/{package}";
const RULE_TEMPLATE: &str = "xpd://rules/{package}/{rule}";

const CONFIG_NAMES: [&str; 2] = ["sgconfig.yml", "sgconfig.yaml"];
const MANIFEST_NAME: &str = "xpd.yml";
const PYPROJECT_NAME: &str = "pyproject.toml";

#[derive(Debug, Clone)]
struct CachedRule {
    package: String,
    rule: String,
    summary: Value,
    message: String,
    doc: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CatalogSource {
    Builtin,
    Project,
}

#[derive(Debug, Clone)]
struct CachedCatalog {
    rules: Vec<CachedRule>,
    packages: Vec<String>,
    source: CatalogSource,
}

type InputStamp = (PathBuf, u128, u64);
type RootCatalogEntry = (Vec<InputStamp>, Arc<CachedCatalog>);

/// Cached per-root rule catalogs invalidated whenever local rule or config mtime/size changes.
#[derive(Debug, Default)]
pub(crate) struct CatalogCache {
    fallback: OnceLock<Arc<CachedCatalog>>,
    by_root: Mutex<HashMap<PathBuf, RootCatalogEntry>>,
}

impl CatalogCache {
    /// Creates an empty cache; built-in rules load lazily on first access.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn builtin(&self) -> Result<Arc<CachedCatalog>, McpError> {
        if let Some(cached) = self.fallback.get() {
            return Ok(Arc::clone(cached));
        }
        let catalog = Catalog::embedded_filtered(None, Style::Default, &Filters::default())
            .map_err(|err| McpError::internal_error(err.to_string(), None))?;
        let built = Arc::new(CachedCatalog::from_catalog(
            &catalog,
            CatalogSource::Builtin,
        ));
        Ok(Arc::clone(self.fallback.get_or_init(|| built)))
    }

    fn load_for_root(&self, root: &Path) -> Result<Arc<CachedCatalog>, McpError> {
        let stamps = collect_rule_inputs(root);
        if stamps.is_empty() {
            return self.builtin();
        }
        if let Ok(guard) = self.by_root.lock()
            && let Some((prev_stamps, cached)) = guard.get(root)
            && *prev_stamps == stamps
        {
            return Ok(Arc::clone(cached));
        }
        let settings =
            Settings::find(root).map_err(|err| McpError::internal_error(err.to_string(), None))?;
        let config = Catalog::config(root, None)
            .map_err(|err| McpError::internal_error(err.to_string(), None))?;
        let catalog = Catalog::load_filtered(
            config.as_deref(),
            None,
            settings.style,
            LocalRuleLanguages::All,
            &Filters::default(),
        )
        .map_err(|err| McpError::internal_error(err.to_string(), None))?;
        let source = if config.is_some() {
            CatalogSource::Project
        } else {
            CatalogSource::Builtin
        };
        let built = Arc::new(CachedCatalog::from_catalog(&catalog, source));
        if let Ok(mut guard) = self.by_root.lock() {
            guard.insert(root.to_path_buf(), (stamps, Arc::clone(&built)));
        }
        Ok(built)
    }

    async fn resolve_for_request(
        &self,
        policy: &ProjectPolicy,
        context: &RequestContext<RoleServer>,
    ) -> Result<Arc<CachedCatalog>, McpError> {
        if let Some(root) = policy.fixed_root() {
            return self.load_for_root(root.path());
        }
        match policy.resolve(context, None).await {
            Ok(RootResolution::Ready(root)) => self.load_for_root(root.path()),
            Ok(RootResolution::InputRequired(_)) | Err(_) => self.builtin(),
        }
    }
}

impl CachedCatalog {
    fn from_catalog(catalog: &Catalog, source: CatalogSource) -> Self {
        let mut rules = Vec::new();
        let mut seen = BTreeSet::new();
        let mut packages = Vec::new();
        for entry in catalog.entries() {
            let package = entry.id.package().to_owned();
            if seen.insert(package.clone()) {
                packages.push(package.clone());
            }
            rules.push(CachedRule {
                package,
                rule: entry.id.name().to_owned(),
                summary: entry.to_summary_json(),
                message: entry.message().to_owned(),
                doc: entry.doc().map(str::to_owned),
            });
        }
        Self {
            rules,
            packages,
            source,
        }
    }

    fn rules_of(&self, package: &str) -> Result<Vec<&CachedRule>, McpError> {
        let found: Vec<&CachedRule> = self
            .rules
            .iter()
            .filter(|entry| entry.package == package)
            .collect();
        if found.is_empty() {
            return Err(McpError::resource_not_found(
                format!(
                    "No pack is named {package:?}. The packs are {}.",
                    self.packages.join(", ")
                ),
                None,
            ));
        }
        Ok(found)
    }

    fn find(&self, package: &str, rule: &str) -> Result<&CachedRule, McpError> {
        let found = self.rules_of(package)?;
        found
            .into_iter()
            .find(|entry| entry.rule == rule)
            .ok_or_else(|| {
                McpError::resource_not_found(
                    format!(
                        "The {package} pack has no rule {rule:?}. Run `xpd catalog` or read `xpd://rules/{package}` to list them."
                    ),
                    None,
                )
            })
    }

    fn complete(&self, name: &str, prefix: &str, chosen_package: Option<&str>) -> Vec<String> {
        let candidates: Vec<&str> = match name {
            "package" => self.packages.iter().map(String::as_str).collect(),
            "rule" => self
                .rules
                .iter()
                .filter(|entry| chosen_package.is_none_or(|pkg| entry.package == pkg))
                .map(|entry| entry.rule.as_str())
                .collect(),
            _ => Vec::new(),
        };
        candidates
            .into_iter()
            .filter(|candidate| candidate.starts_with(prefix))
            .take(100)
            .map(str::to_owned)
            .collect()
    }
}

fn collect_rule_inputs(root: &Path) -> Vec<InputStamp> {
    let Ok(boundary) = root.canonicalize() else {
        return Vec::new();
    };
    let mut files = vec![
        boundary.join(CONFIG_NAMES[0]),
        boundary.join(CONFIG_NAMES[1]),
        boundary.join(MANIFEST_NAME),
        boundary.join(PYPROJECT_NAME),
    ];
    let config = CONFIG_NAMES
        .iter()
        .map(|name| boundary.join(name))
        .find(|path| path.is_file());
    if let Some(config_path) = config {
        let manifest = boundary.join(MANIFEST_NAME);
        let mut dirs = yaml_folders(&config_path, "ruleDirs", &boundary);
        dirs.extend(yaml_folders(&config_path, "utilDirs", &boundary));
        dirs.extend(yaml_folders(&manifest, "ruleDirs", &boundary));
        for dir in dirs {
            if dir.is_dir() {
                collect_yaml_files(&dir, &boundary, &mut files);
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut stamps = Vec::new();
    for path in files {
        if seen.insert(path.clone())
            && let Some(stamp) = file_stamp(&path)
        {
            stamps.push(stamp);
        }
    }
    stamps
}

fn yaml_folders(config: &Path, key: &str, boundary: &Path) -> Vec<PathBuf> {
    let Ok(text) = fs::read_to_string(config) else {
        return Vec::new();
    };
    let Ok(Value::Object(root_map)) = serde_saphyr::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let mut entries = vec![&root_map];
    if let Some(Value::Array(packs)) = root_map.get("packs") {
        for pack in packs {
            if let Value::Object(map) = pack {
                entries.push(map);
            }
        }
    }
    let base = config.parent().unwrap_or(boundary);
    let mut found = Vec::new();
    for entry in entries {
        let Some(Value::Array(names)) = entry.get(key) else {
            continue;
        };
        for item in names {
            let Some(rel) = item.as_str() else {
                continue;
            };
            let Ok(resolved) = base.join(rel).canonicalize() else {
                continue;
            };
            if resolved.starts_with(boundary) {
                found.push(resolved);
            }
        }
    }
    found
}

fn collect_yaml_files(dir: &Path, boundary: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_yaml_files(&path, boundary, out);
            continue;
        }
        let is_yaml = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| matches!(ext, "yml" | "yaml"));
        if !is_yaml {
            continue;
        }
        if let Ok(resolved) = path.canonicalize()
            && resolved.starts_with(boundary)
        {
            out.push(resolved);
        }
    }
}

fn file_stamp(path: &Path) -> Option<InputStamp> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some((path.to_path_buf(), modified, meta.len()))
}

#[derive(Debug, Deserialize)]
struct ParsedFrontmatter {
    name: Option<String>,
    description: Option<String>,
}

fn parse_skill_frontmatter(skill: &SkillSource) -> SkillFrontmatter {
    let body = skill
        .files
        .iter()
        .find(|file| file.path == "SKILL.md")
        .map(|file| file.text)
        .unwrap_or_default();
    if let Some(rest) = body.strip_prefix("---\n")
        && let Some((yaml_block, _)) = rest.split_once("\n---")
        && let Ok(parsed) = serde_saphyr::from_str::<ParsedFrontmatter>(yaml_block)
    {
        let name = parsed.name.unwrap_or_else(|| skill.name.to_owned());
        let description = parsed
            .description
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| format!("Embedded {name} agent skill."));
        return SkillFrontmatter::new(name, description);
    }
    SkillFrontmatter::new(skill.name, format!("Embedded {} agent skill.", skill.name))
}

fn build_skill(skill: &SkillSource) -> Skill {
    let primary_uri = format!("skill://{}/SKILL.md", skill.name);
    let frontmatter = parse_skill_frontmatter(skill);
    let files: Vec<SkillResource> = skill
        .files
        .iter()
        .map(|file| {
            let uri = format!("skill://{}/{}", skill.name, file.path);
            SkillResource::from_bytes(uri, file.text.as_bytes())
        })
        .collect();
    Skill::new(primary_uri, frontmatter, SkillResources::Files(files))
}

/// Handles SEP-2640 `skills/list` for all embedded skills (`xpd`, `xpd-look`, `xpd-quest`).
pub(crate) fn list_skills() -> ListSkillsResult {
    let items: Vec<Skill> = skills::all().iter().map(build_skill).collect();
    let mut result = ListSkillsResult::with_all_items(items);
    result.ttl_ms = Some(STATIC_CACHE_TTL_MS);
    result.cache_scope = Some(CacheScope::Public);
    result
}

/// Handles SEP-2640 `skills/get` by skill URI.
pub(crate) fn get_skill(uri: &str) -> Result<GetSkillResult, McpError> {
    for skill in skills::all() {
        let primary_uri = format!("skill://{}/SKILL.md", skill.name);
        if uri == primary_uri {
            return Ok(GetSkillResult::new(build_skill(skill))
                .with_ttl_ms(STATIC_CACHE_TTL_MS)
                .with_cache_scope(CacheScope::Public));
        }
    }
    let valid: Vec<String> = skills::all()
        .iter()
        .map(|skill| format!("skill://{}/SKILL.md", skill.name))
        .collect();
    Err(McpError::invalid_params(
        format!(
            "xpd-mcp: unknown skill URI '{uri}' (expected one of: {})",
            valid.join(", ")
        ),
        None,
    ))
}

fn assistant_annotations(priority: f32) -> Annotations {
    Annotations::default()
        .with_priority(priority)
        .with_audience(vec![Role::Assistant])
}

/// Lists static MCP resources (version, rules catalog, and embedded skills).
pub(crate) fn list_resources() -> ListResourcesResult {
    let mut resources = vec![
        Resource::new(VERSION_URI, "version")
            .with_title("xpd Version")
            .with_description("The version of the xpd binary that this server runs.")
            .with_mime_type("text/plain")
            .with_annotations(
                Annotations::default()
                    .with_priority(0.2)
                    .with_audience(vec![Role::User, Role::Assistant]),
            ),
        Resource::new(RULES_URI, "rules")
            .with_title("xpd Rule Catalog")
            .with_description("Every rule and package check of xpd, without their documentation.")
            .with_mime_type("application/json")
            .with_annotations(assistant_annotations(0.5)),
    ];
    for skill in skills::all() {
        let uri = format!("skill://{}/SKILL.md", skill.name);
        let frontmatter = parse_skill_frontmatter(skill);
        let size = skill
            .files
            .iter()
            .find(|file| file.path == "SKILL.md")
            .map_or(0, |file| u64::try_from(file.text.len()).unwrap_or(0));
        resources.push(
            Resource::new(uri, format!("{}-skill", skill.name))
                .with_title(format!("{} Agent Skill", skill.name))
                .with_description(frontmatter.description)
                .with_mime_type("text/markdown")
                .with_size(size)
                .with_annotations(assistant_annotations(0.8)),
        );
    }
    let mut result = ListResourcesResult::with_all_items(resources);
    result.ttl_ms = Some(STATIC_CACHE_TTL_MS);
    result.cache_scope = Some(CacheScope::Public);
    result
}

/// Lists parameterized MCP resource templates for rule packs and rule documentation.
pub(crate) fn list_resource_templates() -> ListResourceTemplatesResult {
    let templates = vec![
        ResourceTemplate::new(PACK_TEMPLATE, "pack-rules")
            .with_title("Pack Rules")
            .with_description(
                "The rules of one pack, such as xpd://rules/pandas, without their documentation.",
            )
            .with_mime_type("application/json")
            .with_annotations(assistant_annotations(0.5)),
        ResourceTemplate::new(RULE_TEMPLATE, "rule-doc")
            .with_title("Rule Documentation")
            .with_description(
                "One rule's documentation, such as xpd://rules/pandas/chained-assignment.",
            )
            .with_mime_type("text/markdown")
            .with_annotations(assistant_annotations(0.5)),
    ];
    let mut result = ListResourceTemplatesResult::with_all_items(templates);
    result.ttl_ms = Some(STATIC_CACHE_TTL_MS);
    result.cache_scope = Some(CacheScope::Public);
    result
}

/// Reads any static resource, embedded skill file, or template-matched rule URI.
pub(crate) async fn read_resource(
    uri: &str,
    policy: &ProjectPolicy,
    context: &RequestContext<RoleServer>,
    cache: &CatalogCache,
) -> Result<ReadResourceResult, McpError> {
    if uri == VERSION_URI {
        return Ok(text_resource(
            uri,
            "text/plain",
            env!("XPD_BUILD_VERSION").to_owned(),
            STATIC_CACHE_TTL_MS,
            CacheScope::Public,
        ));
    }
    if let Some(rest) = uri.strip_prefix("skill://") {
        return read_skill_file(uri, rest);
    }
    if uri == RULES_URI {
        let catalog = cache.resolve_for_request(policy, context).await?;
        let summaries: Vec<&Value> = catalog.rules.iter().map(|entry| &entry.summary).collect();
        let text = serde_json::to_string(&summaries)
            .map_err(|err| McpError::internal_error(err.to_string(), None))?;
        let (ttl, scope) = catalog_cache_hint(&catalog);
        return Ok(text_resource(uri, "application/json", text, ttl, scope));
    }
    if let Some(rest) = uri.strip_prefix("xpd://rules/") {
        let catalog = cache.resolve_for_request(policy, context).await?;
        let (ttl, scope) = catalog_cache_hint(&catalog);
        if let Some((package, rule)) = rest.split_once('/') {
            let found = catalog.find(package, rule)?;
            let markdown = found
                .doc
                .clone()
                .unwrap_or_else(|| format!("#### {}\n\n{}\n", found.rule, found.message));
            return Ok(text_resource(uri, "text/markdown", markdown, ttl, scope));
        }
        let found = catalog.rules_of(rest)?;
        let summaries: Vec<&Value> = found.into_iter().map(|entry| &entry.summary).collect();
        let text = serde_json::to_string(&summaries)
            .map_err(|err| McpError::internal_error(err.to_string(), None))?;
        return Ok(text_resource(uri, "application/json", text, ttl, scope));
    }
    Err(McpError::resource_not_found(
        format!("xpd-mcp: unknown resource URI '{uri}'"),
        None,
    ))
}

fn catalog_cache_hint(catalog: &CachedCatalog) -> (u64, CacheScope) {
    match catalog.source {
        CatalogSource::Project => (DYNAMIC_CACHE_TTL_MS, CacheScope::Private),
        CatalogSource::Builtin => (STATIC_CACHE_TTL_MS, CacheScope::Public),
    }
}

fn read_skill_file(uri: &str, rest: &str) -> Result<ReadResourceResult, McpError> {
    let Some((skill_name, rel_path)) = rest.split_once('/') else {
        return Err(McpError::resource_not_found(
            format!("xpd-mcp: invalid skill URI '{uri}'"),
            None,
        ));
    };
    for skill in skills::all() {
        if skill.name == skill_name
            && let Some(file) = skill.files.iter().find(|item| item.path == rel_path)
        {
            let ext = Path::new(rel_path).extension().and_then(|e| e.to_str());
            let mime = if ext.is_some_and(|e| e.eq_ignore_ascii_case("md")) {
                "text/markdown"
            } else if ext
                .is_some_and(|e| e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml"))
            {
                "application/yaml"
            } else {
                "text/plain"
            };
            return Ok(text_resource(
                uri,
                mime,
                file.text.to_owned(),
                STATIC_CACHE_TTL_MS,
                CacheScope::Public,
            ));
        }
    }
    Err(McpError::resource_not_found(
        format!("xpd-mcp: unknown skill resource '{uri}'"),
        None,
    ))
}

fn text_resource(
    uri: &str,
    mime_type: &str,
    text: String,
    ttl_ms: u64,
    scope: CacheScope,
) -> ReadResourceResult {
    ReadResourceResult::new(vec![
        ResourceContents::text(text, uri).with_mime_type(mime_type),
    ])
    .with_ttl_ms(ttl_ms)
    .with_cache_scope(scope)
}

/// Lists all workflow prompts exposed by `xpd`.
pub(crate) fn list_prompts() -> ListPromptsResult {
    let prompts = vec![
        Prompt::new(
            "lint_and_fix",
            Some("Lint a path with xpd, fix what it reports, and lint again until it is clean."),
            Some(vec![
                PromptArgument::new("path")
                    .with_title("Path")
                    .with_description("A file or folder inside the project root.")
                    .with_required(false),
            ]),
        )
        .with_title("Lint and Fix"),
        Prompt::new(
            "review",
            Some("Review a file, a folder or a diff against xpd's rules and the Python review skill."),
            Some(vec![
                PromptArgument::new("target")
                    .with_title("Target")
                    .with_description("A path inside the project root, or a git range such as main..HEAD.")
                    .with_required(true),
                PromptArgument::new("package")
                    .with_title("Package")
                    .with_description("Look closest at this pack's rules, such as pandas.")
                    .with_required(false),
                PromptArgument::new("rule")
                    .with_title("Rule")
                    .with_description("Look closest at this rule, such as chained-assignment.")
                    .with_required(false),
            ]),
        )
        .with_title("Review Python Code"),
        Prompt::new(
            "refactor_data_logic",
            Some("Refactor data logic and prove with `xpd equiv` that the result did not change."),
            Some(vec![
                PromptArgument::new("path")
                    .with_title("Script Path")
                    .with_description("The script to refactor, inside the project root.")
                    .with_required(true),
                PromptArgument::new("goal")
                    .with_title("Refactor Goal")
                    .with_description("What the refactor should achieve, such as \"replace the row loop\".")
                    .with_required(true),
            ]),
        )
        .with_title("Refactor Data Logic"),
        Prompt::new(
            "build_pipeline",
            Some("Build a scikit-learn model from a data file, save it with its contract, and prove with `xpd check`, `xpo modeling`, and `xpd equiv` that a new Python process predicts from the saved file."),
            Some(vec![
                PromptArgument::new("data")
                    .with_title("Data File")
                    .with_description("The data file, inside the project root.")
                    .with_required(true),
                PromptArgument::new("target")
                    .with_title("Target Column")
                    .with_description("The column the model predicts.")
                    .with_required(true),
                PromptArgument::new("task")
                    .with_title("Task")
                    .with_description("The task in plain words, before choosing a library.")
                    .with_required(false),
            ]),
        )
        .with_title("Build Model Pipeline"),
    ];
    let mut result = ListPromptsResult::with_all_items(prompts);
    result.ttl_ms = Some(STATIC_CACHE_TTL_MS);
    result.cache_scope = Some(CacheScope::Public);
    result
}

/// Renders one requested prompt with argument validation.
pub(crate) fn get_prompt(request: &GetPromptRequestParams) -> Result<GetPromptResult, McpError> {
    let arg = |key: &str| -> Option<&str> {
        request
            .arguments
            .as_ref()
            .and_then(|map| map.get(key))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
    };
    match request.name.as_str() {
        "lint_and_fix" => Ok(render_lint_and_fix(arg("path").unwrap_or("."))),
        "review" => render_review(arg("target"), arg("package"), arg("rule")),
        "refactor_data_logic" => render_refactor(arg("path"), arg("goal")),
        "build_pipeline" => render_build_pipeline(arg("data"), arg("target"), arg("task")),
        other => Err(McpError::invalid_params(
            format!("xpd-mcp: unknown prompt '{other}'"),
            None,
        )),
    }
}

fn render_lint_and_fix(path: &str) -> GetPromptResult {
    let text = format!(
        "Lint {path} with xpd and fix what it finds.\n\n\
         1. Run `xpd check {path} --format json`.\n\
         2. Run `xpd check {path} --fix` to write the safe fixes.\n\
         3. For each issue left, read the rule with `xpd find <pack>/<rule>` and change the code as its\n\
            example shows. Fix every `error`. Fix a `warning` unless you can say why the code is right\n\
            here, and say so. Don't silence rules.\n\
         4. If an issue has an unsafe fix, ask the user before you run `xpd check {path} --fix\n\
            --unsafe-fixes`. Read the diff afterwards.\n\
         5. A `pandas/missing-<package>` warning names a package the project lacks. Ask the user before\n\
            you add it.\n\
         6. Run `xpd check {path}` again. You are done when it reports no error and every warning left\n\
            has a reason."
    );
    GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
        .with_description("Lint a path with xpd and fix reported issues")
}

fn render_review(
    target: Option<&str>,
    package: Option<&str>,
    rule: Option<&str>,
) -> Result<GetPromptResult, McpError> {
    let target =
        target.ok_or_else(|| McpError::invalid_params("review requires `target`", None))?;
    let focus = match (package, rule) {
        (Some(pkg), Some(rule_name)) => format!(
            "\nLook closest at the rule {pkg}/{rule_name}. Read xpd://rules/{pkg}/{rule_name} first."
        ),
        (Some(pkg), None) => {
            format!("\nLook closest at the {pkg} rules. xpd://rules/{pkg} lists them.")
        }
        _ => String::new(),
    };
    let text = format!(
        "Review {target} and report what is slow, wrong or hard to maintain.{focus}\n\n\
         1. Read {PRIMARY_SKILL_URI} and follow it. It cites a rule for every finding.\n\
         2. If {target} is a git range, list the changed .py files with git and review those.\n\
         3. Run `xpd check <files> --format json`. Each issue is a finding. Cite it as\n\
            `<package>/<rule>` and read its documentation with `xpd find <package>/<rule>` or\n\
            `xpd://rules/<package>/<rule>`.\n\
         4. Then read the code for what a linter cannot see, as the skill describes.\n\
         5. Report the findings, worst first, each with the file and line, the rule, and the fix. Change\n\
            no file unless the user asks."
    );
    Ok(
        GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
            .with_description("Review Python code against xpd rules and skill guidance"),
    )
}

fn render_refactor(path: Option<&str>, goal: Option<&str>) -> Result<GetPromptResult, McpError> {
    let path =
        path.ok_or_else(|| McpError::invalid_params("refactor_data_logic requires `path`", None))?;
    let goal =
        goal.ok_or_else(|| McpError::invalid_params("refactor_data_logic requires `goal`", None))?;
    let text = format!(
        "Refactor {path} so that: {goal}\n\n\
         1. Inspect the data file's schema, dtypes, nulls, and sizes first so your choices fit the\n\
            real data.\n\
         2. The script must leave its output in a variable named `result`. Add one if it is missing,\n\
            and commit that before you change anything else, so the commit holds the old script.\n\
         3. Change {path}. Run `xpd check {path}` and fix what it reports.\n\
         4. Run `xpd equiv {path} --since HEAD`. The refactor is done only when it prints\n\
            `\"equivalent\": true`. If it prints false, read `detail` and fix the new code, not the\n\
            comparison.\n\
         5. Tell the user what changed and that `xpd equiv` passed."
    );
    Ok(
        GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
            .with_description("Refactor data logic and verify equivalence with xpd equiv"),
    )
}

fn render_build_pipeline(
    data: Option<&str>,
    target: Option<&str>,
    task: Option<&str>,
) -> Result<GetPromptResult, McpError> {
    let data =
        data.ok_or_else(|| McpError::invalid_params("build_pipeline requires `data`", None))?;
    let target =
        target.ok_or_else(|| McpError::invalid_params("build_pipeline requires `target`", None))?;
    let found = task.map_or_else(|| format!("predict {target}"), str::to_owned);
    let text = format!(
        "Build a model that predicts {target} from {data}. Write three scripts in the \
         project root, which is where each of them runs, and save the model in the folder model.\n\n\
         First run `xpd find \"{found}\" --format json`, then `xpd find <name> --format json` on the\n\
         candidates. Keep each candidate's kind, name, signature, summary and guarding rules. Kinds may\n\
         include recipes as well as symbols and rules. Choose a candidate and state why. For a recipe,\n\
         name its indexed callable symbols too.\n\
         Check the project's dependency declaration and environment. Say when a chosen library is\n\
         not installed. Get permission before adding it through the project's dependency manager.\n\
         Never install silently, and do not treat successful discovery as proof of installation.\n\n\
         1. Inspect {data} for real dtypes, nulls, and distinct values (the target must have no nulls).\n\
         2. Write features.py. It holds the features that read one row at a time, as step code: each\n\
            step returns `frame.assign(...)`, and one function runs them as `frame.pipe(a).pipe(b)`.\n\
            A step reads only input columns and columns of earlier steps, and never {target}.\n\
         3. Write train.py.\n\
            - Split once with `train_test_split` and a `random_state`, before anything is fitted.\n\
            - Build one `sklearn.pipeline.Pipeline` that holds every step. Put\n\
              `FunctionTransformer` on the function of features.py first, so the model takes the raw\n\
              columns of {data}. Put fitted preprocessing such as `ColumnTransformer` after that\n\
              step and before the estimator, so cross-validation fits it inside each training fold.\n\
            - Score it with cross-validation on the training rows, with a seeded splitter.\n\
              Record its class and literal arguments under `validation.splitter`. Save scores without\n\
              rounding. Then fit it on the training rows and score the held out rows once.\n\
              Choose no setting by that score.\n\
            - Save the Pipeline with joblib to model/model.joblib, and save model/contract.json in\n\
              the shape below.\n\
            - List features.py under `code` in the contract's `model`. The saved Pipeline holds the\n\
              function by its module and name, so the model loads only where features.py can be\n\
              imported.\n\
            - Leave what the model says about the held out rows in `result`, with the rows' index: the\n\
              class probabilities as a DataFrame, or the predictions of a regressor as a Series. Two\n\
              models with other fitted values then leave another `result`, where their classes could\n\
              still agree.\n\
         4. Write predict.py. It reads model/contract.json and the files the contract names. It\n\
            raises when the input columns or dtypes of {data} differ from the contract, when\n\
            scikit-learn is another version, or when a file under `code` is missing. It repeats the\n\
            split from the contract, loads the model, and leaves the same in `result` as train.py\n\
            does.\n\
         5. Call `discovery_gate` with the three scripts as paths and the discovery record:\n\
            the question as `{{\"task\": \"{found}\"}}`, the candidates you read, and the choice with its\n\
            name, reason and symbols. Stop and fix the scripts when its gate fails.\n\
         6. Run `xpd check train.py predict.py features.py`, `xpo modeling` on the project, and\n\
            `xpd equiv train.py predict.py` to prove that the scripts have no lint errors and that a\n\
            fresh process predicts the exact same `result` from the saved model.\n\n\
         The contract, with the values of the run in place of these:\n\n\
         ```json\n\
         {{\n\
           \"data\": {{\"file\": \"{data}\", \"target\": \"{target}\", \"rows\": 344}},\n\
           \"split\": {{\"seed\": 0, \"test_size\": 0.25, \"stratified\": true, \"train_rows\": 258, \"test_rows\": 86}},\n\
           \"inputs\": [{{\"column\": \"body_mass_g\", \"dtype\": \"float64\"}}],\n\
           \"steps\": [{{\"name\": \"features\", \"estimator\": \"FunctionTransformer\"}}],\n\
           \"validation\": {{\n\
             \"scoring\": \"accuracy\", \"folds\": 5,\n\
             \"splitter\": {{\"class\": \"StratifiedKFold\",\n\
                          \"args\": {{\"n_splits\": 5, \"shuffle\": true, \"random_state\": 0}}}},\n\
             \"cv_scores\": [0.98], \"test_score\": 0.99\n\
           }},\n\
           \"model\": {{\n\
             \"file\": \"model/model.joblib\",\n\
             \"type\": \"sklearn.pipeline.Pipeline\",\n\
             \"versions\": {{\"python\": \"3.13.1\", \"scikit-learn\": \"1.8.0\", \"pandas\": \"3.0.0\"}},\n\
             \"code\": [\"features.py\"]\n\
           }}\n\
         }}\n\
         ```"
    );
    Ok(
        GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
            .with_description("Build, verify, and contract-check a scikit-learn pipeline"),
    )
}

/// Provides autocompletion for prompt arguments and resource template parameters.
pub(crate) async fn complete(
    request: &CompleteRequestParams,
    policy: &ProjectPolicy,
    context: &RequestContext<RoleServer>,
    cache: &CatalogCache,
) -> Result<CompleteResult, McpError> {
    let supported = match &request.r#ref {
        Reference::Prompt(_) => true,
        Reference::Resource(resource_ref) => {
            resource_ref.uri == PACK_TEMPLATE || resource_ref.uri == RULE_TEMPLATE
        }
        _ => false,
    };
    if !supported {
        let info = CompletionInfo::with_all_values(Vec::new())
            .map_err(|err| McpError::internal_error(err, None))?;
        return Ok(CompleteResult::new(info));
    }
    let catalog = cache.resolve_for_request(policy, context).await?;
    let chosen_package = request
        .context
        .as_ref()
        .and_then(|ctx| ctx.arguments.as_ref())
        .and_then(|args| args.get("package"))
        .map(String::as_str);
    let values = catalog.complete(
        request.argument.name.as_str(),
        request.argument.value.as_str(),
        chosen_package,
    );
    let info = CompletionInfo::with_all_values(values)
        .map_err(|err| McpError::internal_error(err, None))?;
    Ok(CompleteResult::new(info))
}
