//! Pure-Rust static Python API indexer for `xpd index`, writing schema-v2 sidecar indexes
//! into `.xpd/indexes/` without requiring `griffe` or importing target code.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail, ensure};
use schemars::JsonSchema;
use serde::Serialize;

use crate::category::IndexCategories;
use crate::index::{
    CODE_DIMENSIONS, CallableKind, Entry, INDEX_SCHEMA, Index, Kind, Member, code_hash,
    prune_sidecar_code_vectors, sidecar_code_vectors_path, sidecar_vectors_path,
    write_sidecar_code_vectors, write_sidecar_vectors,
};
use crate::output::Format;
use crate::python_ast::resolved_call;
use crate::python_outline::{ParameterText, function_parameters};
use crate::recursion_shape::recursion_tags;
use crate::return_identity::canonical_return_expression;
use crate::source::resolve_inside;
use crate::syntax::{self, Node};
use crate::toml;
use crate::venv::Venv;
use xpd_rules::workspace::inline_expressions;

/// Controls whether single-underscore private definitions are retained during indexing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Visibility {
    /// Include private definitions for local filesystem targets, exclude for installed `.venv` packages.
    #[default]
    Auto,
    /// Always include single-underscore private definitions.
    IncludePrivate,
    /// Keep only public definitions.
    PublicOnly,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetOrigin {
    Local,
    Installed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SymbolScope {
    IncludePrivate,
    PublicOnly,
}

impl Visibility {
    fn resolve(self, origin: TargetOrigin) -> SymbolScope {
        match self {
            Self::Auto => match origin {
                TargetOrigin::Local => SymbolScope::IncludePrivate,
                TargetOrigin::Installed => SymbolScope::PublicOnly,
            },
            Self::IncludePrivate => SymbolScope::IncludePrivate,
            Self::PublicOnly => SymbolScope::PublicOnly,
        }
    }
}

#[derive(Debug)]
pub(crate) struct IndexOptions {
    pub(crate) target: String,
    pub(crate) package: Option<String>,
    pub(crate) version: Option<String>,
    pub(crate) out: Option<PathBuf>,
    pub(crate) write_vectors: bool,
    pub(crate) visibility: Visibility,
    /// The folder that every written file must be inside. `None` lets `out` name any folder.
    pub(crate) confine_to: Option<PathBuf>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct IndexSummary {
    pub(crate) schema_version: u32,
    pub(crate) package: String,
    pub(crate) version: String,
    pub(crate) entries: usize,
    pub(crate) output: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) vectors: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) code_vectors: Option<String>,
}

struct ResolvedTarget {
    source_path: PathBuf,
    package: String,
    version: String,
    origin: TargetOrigin,
}

impl IndexOptions {
    /// Indexes a local directory/file or installed `.venv` package anchored at `root`.
    pub(crate) fn run_in(&self, root: &Path) -> Result<IndexSummary> {
        let resolved = resolve_target(
            root,
            &self.target,
            self.package.as_deref(),
            self.version.as_deref(),
        )?;
        check_package_name(&resolved.package)?;
        let scope = self.visibility.resolve(resolved.origin);
        let indexed = index_source_tree(&resolved.source_path, &resolved.package, scope)?;

        let out_dir = self.out.as_ref().map_or_else(
            || root.join(".xpd").join("indexes"),
            |p| {
                if p.is_absolute() {
                    p.clone()
                } else {
                    root.join(p)
                }
            },
        );
        let out_file = out_dir.join(format!("{}.json", resolved.package));
        let code_vec_path = sidecar_code_vectors_path(&out_file);
        let vec_path = sidecar_vectors_path(&out_file);
        if let Some(folder) = &self.confine_to {
            for path in [&out_file, &vec_path, &code_vec_path] {
                resolve_inside(folder, path)?;
            }
        }
        fs::create_dir_all(&out_dir)
            .with_context(|| format!("cannot create {}", out_dir.display()))?;

        let doc = Index {
            schema_version: INDEX_SCHEMA,
            package: resolved.package.clone(),
            version: resolved.version.clone(),
            entries: indexed.entries,
            recipes: None,
            categories: IndexCategories::default(),
        };
        let payload = serde_json::to_string_pretty(&doc)?;
        fs::write(&out_file, format!("{payload}\n"))
            .with_context(|| format!("cannot write {}", out_file.display()))?;

        let (vectors, code_vectors) = if self.write_vectors {
            write_sidecar_vectors(std::slice::from_ref(&out_file), &vec_path)?;
            write_sidecar_code_vectors(&indexed.code_sources, &code_vec_path, CODE_DIMENSIONS)?;
            (
                Some(vec_path.display().to_string()),
                Some(code_vec_path.display().to_string()),
            )
        } else {
            prune_sidecar_code_vectors(&indexed.code_sources, &code_vec_path)?;
            (None, None)
        };

        Ok(IndexSummary {
            schema_version: INDEX_SCHEMA,
            package: resolved.package,
            version: resolved.version,
            entries: doc.entries.len(),
            output: out_file.display().to_string(),
            vectors,
            code_vectors,
        })
    }

    /// Indexes a local directory/file or installed `.venv` package into a schema-v2 JSON sidecar.
    pub(crate) fn run(self, format: Format) -> Result<ExitCode> {
        let cwd = std::env::current_dir()?;
        let summary = self.run_in(&cwd)?;
        match format {
            Format::Json => println!("{}", serde_json::to_string(&summary)?),
            Format::Text => {
                println!(
                    "xpd index: {} {} ({} entries) -> {}",
                    summary.package, summary.version, summary.entries, summary.output
                );
                if let Some(vec_file) = &summary.vectors {
                    println!("xpd index: vectors -> {vec_file}");
                }
                if let Some(code_vec_file) = &summary.code_vectors {
                    println!("xpd index: code vectors -> {code_vec_file}");
                }
            }
        }
        Ok(ExitCode::SUCCESS)
    }
}

/// Checks that `package`, which names the index file, is not a path to some other folder.
fn check_package_name(package: &str) -> Result<()> {
    let is_file_name = Path::new(package).file_name() == Some(package.as_ref());
    ensure!(
        is_file_name && !package.contains(['/', '\\', ':']),
        "package name `{package}` must not be a path"
    );
    Ok(())
}

fn resolve_target(
    cwd: &Path,
    target: &str,
    package_override: Option<&str>,
    version_override: Option<&str>,
) -> Result<ResolvedTarget> {
    let candidate = cwd.join(target);
    if candidate.is_dir() || candidate.is_file() {
        let canonical = fs::canonicalize(&candidate).unwrap_or(candidate);
        let default_pkg = canonical
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| !stem.is_empty())
            .with_context(|| format!("cannot derive package name from {}", canonical.display()))?;
        let package = package_override.unwrap_or(default_pkg).to_owned();
        let version = version_override
            .map(ToOwned::to_owned)
            .or_else(|| nearest_pyproject_version(&canonical))
            .unwrap_or_else(|| "local".to_owned());
        return Ok(ResolvedTarget {
            source_path: canonical,
            package,
            version,
            origin: TargetOrigin::Local,
        });
    }

    let venv = Venv::find_from(cwd).with_context(|| {
        format!("target `{target}` does not exist on disk and no .venv or $VIRTUAL_ENV was found")
    })?;
    let module_rel = target.replace('.', "/");
    let mut found: Option<PathBuf> = None;
    for site in venv.site_dirs() {
        let dir_path = site.join(&module_rel);
        if dir_path.is_dir() {
            found = Some(dir_path);
            break;
        }
        let file_path = site.join(format!("{module_rel}.py"));
        if file_path.is_file() {
            found = Some(file_path);
            break;
        }
    }
    let Some(source_path) = found else {
        bail!(
            "cannot find `{target}` on disk or in {}",
            venv.root().display()
        );
    };
    let root_pkg = target.split('.').next().unwrap_or(target);
    let package = package_override.unwrap_or(target).to_owned();
    let dists = venv.distributions();
    let version = version_override
        .map(ToOwned::to_owned)
        .or_else(|| {
            dists
                .version(target)
                .or_else(|| dists.version(root_pkg))
                .map(ToString::to_string)
        })
        .unwrap_or_else(|| "installed".to_owned());
    Ok(ResolvedTarget {
        source_path,
        package,
        version,
        origin: TargetOrigin::Installed,
    })
}

fn nearest_pyproject_version(start: &Path) -> Option<String> {
    let dir = if start.is_file() {
        start.parent()?
    } else {
        start
    };
    for ancestor in dir.ancestors() {
        let file = ancestor.join("pyproject.toml");
        if let Ok(Some(doc)) = toml::read(&file)
            && let Some(ver) =
                toml::get(&doc, &["project", "version"]).and_then(|item| item.as_str())
        {
            return Some(ver.to_owned());
        }
    }
    None
}

fn collect_python_files(root: &Path) -> Result<Vec<PathBuf>> {
    if root.is_file() {
        return Ok(vec![root.to_path_buf()]);
    }
    let walk = ignore::WalkBuilder::new(root)
        .standard_filters(false)
        .follow_links(true)
        .filter_entry(|entry| {
            let Some(name) = entry.file_name().to_str() else {
                return false;
            };
            let is_dir = entry.file_type().is_some_and(|kind| kind.is_dir());
            entry.depth() == 0
                || !is_dir
                || !(matches!(
                    name,
                    "__pycache__" | ".git" | ".venv" | "tests" | "test" | "build" | "dist"
                ) || name.ends_with(".egg-info")
                    || name.ends_with(".dist-info"))
        })
        .build();
    let mut files = Vec::new();
    for entry in walk {
        let entry = entry.with_context(|| format!("cannot walk {}", root.display()))?;
        let name = entry.file_name().to_string_lossy();
        if entry.file_type().is_some_and(|kind| !kind.is_dir())
            && entry.path().extension().is_some_and(|ext| ext == "py")
            && !name.starts_with("test_")
            && !name.ends_with("_test.py")
        {
            files.push(entry.into_path());
        }
    }
    files.sort();
    Ok(files)
}

fn module_path_for(root: &Path, file: &Path, package: &str) -> String {
    if root.is_file() {
        return package.to_owned();
    }
    let Ok(rel) = file.strip_prefix(root) else {
        return package.to_owned();
    };
    let mut parts = vec![package.to_owned()];
    for comp in rel.components() {
        let part = comp.as_os_str().to_string_lossy();
        if part == "__init__.py" {
            continue;
        }
        let stem = part.strip_suffix(".py").unwrap_or(&part);
        if !stem.is_empty() {
            parts.push(stem.to_owned());
        }
    }
    parts.join(".")
}

struct IndexedTree {
    entries: Vec<Entry>,
    code_sources: BTreeMap<String, String>,
}

fn index_source_tree(source_path: &Path, package: &str, scope: SymbolScope) -> Result<IndexedTree> {
    let py_files = collect_python_files(source_path)?;
    let mut entries_by_name: BTreeMap<String, Entry> = BTreeMap::new();
    let mut code_sources: BTreeMap<String, String> = BTreeMap::new();
    let mut reexports: Vec<(String, String)> = Vec::new();

    for file in &py_files {
        let Ok(src) = fs::read_to_string(file) else {
            continue;
        };
        let module_name = module_path_for(source_path, file, package);
        let parsed = syntax::parse(&src);
        let root = parsed.root();

        collect_reexports(&parsed, &module_name, file, &mut reexports);
        extract_module_entries(
            &root,
            &src,
            package,
            &module_name,
            scope,
            &mut entries_by_name,
            &mut code_sources,
        );
    }

    for (target_name, alias_name) in resolved_reexports(&reexports) {
        if !entries_by_name.contains_key(alias_name)
            && let Some(entry) = entries_by_name.get_mut(target_name)
        {
            entry.aliases.push(alias_name.to_owned());
        }
    }
    Ok(IndexedTree {
        entries: entries_by_name.into_values().collect(),
        code_sources,
    })
}

/// Resolve public names to their defining symbols regardless of file order. A cycle
/// or competing bindings cannot prove a signature, so leave those names unresolved.
pub(crate) fn resolved_reexports<'a>(
    edges: impl IntoIterator<Item = &'a (String, String)>,
) -> Vec<(&'a str, &'a str)> {
    let mut targets = BTreeMap::new();
    for (target, alias) in edges {
        targets
            .entry(alias.as_str())
            .and_modify(|entry| *entry = None)
            .or_insert(Some(target.as_str()));
    }
    targets
        .keys()
        .filter_map(|&alias| {
            let mut seen = BTreeSet::new();
            let mut name = alias;
            while let Some(target) = targets.get(name) {
                if !seen.insert(name) {
                    return None;
                }
                name = (*target)?;
            }
            Some((name, alias))
        })
        .collect()
}

pub(crate) fn collect_reexports(
    tree: &syntax::Root,
    module_name: &str,
    file: &Path,
    out: &mut Vec<(String, String)>,
) {
    let package = file.file_name().is_some_and(|name| name == "__init__.py");
    let exports = if package {
        None
    } else {
        let Some(items) = crate::codemod::python_workspace::literal_exports(tree) else {
            return;
        };
        Some(
            items
                .iter()
                .filter_map(syntax::python_string_literal)
                .collect::<BTreeSet<_>>(),
        )
    };
    for child in tree
        .root()
        .named_children()
        .filter(|n| n.kind() == "import_from_statement")
    {
        let Some(from_mod) = child.field("module_name") else {
            continue;
        };
        let raw = from_mod.text();
        let tail = raw.trim_start_matches('.');
        let dots = raw.len() - tail.len();
        let resolved = if dots == 0 {
            raw.into_owned()
        } else {
            let mut base = module_name;
            for _ in 0..dots - usize::from(package) {
                base = base.rsplit_once('.').map_or("", |(parent, _)| parent);
            }
            if base.is_empty() {
                continue;
            }
            if tail.is_empty() {
                base.to_owned()
            } else {
                format!("{base}.{tail}")
            }
        };
        for item in child.field_children("name") {
            let name = item.field("name").unwrap_or_else(|| item.clone());
            let alias = item.field("alias").unwrap_or_else(|| name.clone());
            let public = alias.text();
            if public.starts_with('_')
                || exports
                    .as_ref()
                    .is_some_and(|names| !names.contains(public.as_ref()))
            {
                continue;
            }
            out.push((
                format!("{resolved}.{}", name.text()),
                format!("{module_name}.{public}"),
            ));
        }
    }
}

fn is_dunder(name: &str) -> bool {
    name.len() >= 4 && name.starts_with("__") && name.ends_with("__")
}

fn should_skip_symbol(name: &str, scope: SymbolScope) -> bool {
    is_dunder(name) || (scope == SymbolScope::PublicOnly && name.starts_with('_'))
}

fn extract_module_entries(
    root: &Node<'_>,
    src: &str,
    package: &str,
    module_name: &str,
    scope: SymbolScope,
    entries: &mut BTreeMap<String, Entry>,
    code_sources: &mut BTreeMap<String, String>,
) {
    let view = xpd_python::SyntaxView::parse(src);
    for child in root.named_children() {
        let definition = if child.kind() == "decorated_definition" {
            let Some(inner) = child.field("definition") else {
                continue;
            };
            inner
        } else {
            child
        };
        match definition.kind().as_ref() {
            "function_definition" => {
                if let Some(mut entry) = extract_function_entry(
                    &definition,
                    view.root(src),
                    src,
                    package,
                    module_name,
                    scope,
                ) {
                    let name = entry.name.clone();
                    let source = &src[definition.range()];
                    entry.code_hash = Some(code_hash(&name, source));
                    entries.entry(name.clone()).or_insert(entry);
                    code_sources
                        .entry(name)
                        .or_insert_with(|| source.to_owned());
                }
            }
            "class_definition" => {
                if let Some(mut entry) =
                    extract_class_entry(&definition, src, package, module_name, scope)
                {
                    let name = entry.name.clone();
                    let source = &src[definition.range()];
                    entry.code_hash = Some(code_hash(&name, source));
                    entries.entry(name.clone()).or_insert(entry);
                    code_sources
                        .entry(name)
                        .or_insert_with(|| source.to_owned());
                }
            }
            _ => {}
        }
    }
}

fn extract_function_entry(
    node: &Node<'_>,
    python_root: xpd_python::PyNode<'_>,
    src: &str,
    package: &str,
    module_name: &str,
    scope: SymbolScope,
) -> Option<Entry> {
    let fn_name = node.field("name")?.text().into_owned();
    if should_skip_symbol(&fn_name, scope) {
        return None;
    }
    let raw_params = function_parameters(src, node);
    let (parameters, parameters_written) = split_parameters(&raw_params, Receiver::Keep);
    let summary = body_docstring_summary(node).unwrap_or_default();
    let full_name = format!("{module_name}.{fn_name}");
    Some(Entry {
        kind: Kind::Symbol,
        package: package.to_owned(),
        name: full_name,
        aliases: Vec::new(),
        defined_in: None,
        callable: Some(CallableKind::Function),
        parameters,
        parameters_written,
        summary,
        keywords: Vec::new(),
        members: Vec::new(),
        rules: Vec::new(),
        recipe: None,
        categories: BTreeSet::new(),
        workflow_role: None,
        installed: None,
        installed_version: None,
        calls: numeric_calls(node),
        return_expression: crate::syntax::same_node(python_root, node)
            .and_then(inline_expressions::return_expression)
            .and_then(|(_, tree)| canonical_return_expression(&tree)),
        recursions: recursion_tags(node),
        code_hash: None,
    })
}

/// The `numpy` and `scipy` functions that `function` calls, resolved through the module's imports
/// (`np.linalg.slogdet` gives `numpy.linalg.slogdet`), in first-use order without repeats.
/// Method calls on values (`x.mean()`) stay out: their receiver type is unknown.
fn numeric_calls(function: &Node<'_>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    function
        .dfs()
        .filter(|node| node.kind() == "call")
        .filter_map(|call| resolved_call(&call))
        .filter(|name| name.starts_with("numpy.") || name.starts_with("scipy."))
        .filter(|name| seen.insert(name.clone()))
        .collect()
}

fn extract_class_entry(
    node: &Node<'_>,
    src: &str,
    package: &str,
    module_name: &str,
    scope: SymbolScope,
) -> Option<Entry> {
    let class_name = node.field("name")?.text().into_owned();
    if should_skip_symbol(&class_name, scope) {
        return None;
    }
    let summary = body_docstring_summary(node).unwrap_or_default();
    let mut init_params = Vec::new();
    let mut init_written = Vec::new();
    let mut members = Vec::new();
    let mut recursions = BTreeSet::new();

    if let Some(body) = node.field("body") {
        for item in body.named_children() {
            let (is_property, func) = if item.kind() == "decorated_definition" {
                let is_prop = item
                    .named_children()
                    .any(|child| child.kind() == "decorator" && child.text().contains("property"));
                let Some(inner) = item.field("definition") else {
                    continue;
                };
                if inner.kind() != "function_definition" {
                    continue;
                }
                (is_prop, inner)
            } else if item.kind() == "function_definition" {
                (false, item)
            } else {
                continue;
            };
            let Some(m_name) = func.field("name").map(|n| n.text().into_owned()) else {
                continue;
            };
            recursions.extend(recursion_tags(&func));
            let raw_params = function_parameters(src, &func);
            let (parameters, parameters_written) = split_parameters(&raw_params, Receiver::Drop);
            if m_name == "__init__" {
                init_params = parameters;
                init_written = parameters_written;
                continue;
            }
            if should_skip_symbol(&m_name, scope) {
                continue;
            }
            members.push(Member {
                name: m_name,
                parameters,
                parameters_written,
                summary: body_docstring_summary(&func).unwrap_or_default(),
                property: is_property,
            });
        }
    }

    let full_name = format!("{module_name}.{class_name}");
    Some(Entry {
        kind: Kind::Symbol,
        package: package.to_owned(),
        name: full_name,
        aliases: Vec::new(),
        defined_in: None,
        callable: Some(CallableKind::Class),
        parameters: init_params,
        parameters_written: init_written,
        summary,
        keywords: Vec::new(),
        members,
        rules: Vec::new(),
        recipe: None,
        categories: BTreeSet::new(),
        workflow_role: None,
        installed: None,
        installed_version: None,
        calls: Vec::new(),
        return_expression: None,
        recursions: recursions.into_iter().collect(),
        code_hash: None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Receiver {
    Keep,
    Drop,
}

fn split_parameters(params: &[ParameterText], receiver: Receiver) -> (Vec<String>, Vec<String>) {
    let mut names = Vec::new();
    let mut written = Vec::new();
    for (idx, param) in params.iter().enumerate() {
        if receiver == Receiver::Drop
            && idx == 0
            && matches!(param.name.as_deref(), Some("self" | "cls"))
        {
            continue;
        }
        if let Some(name) = &param.name {
            names.push(name.clone());
        }
        written.push(param.written.clone());
    }
    (names, written)
}

fn body_docstring_summary(node: &Node<'_>) -> Option<String> {
    let body = node.field("body")?;
    let first = body
        .named_children()
        .find(|child| !child.kind().contains("comment"))?;
    if first.kind() != "expression_statement" {
        return None;
    }
    let string_node = first.named_children().next()?;
    let raw = syntax::python_string_literal(&string_node)?;
    let line = raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut summary: String = line.chars().take(160).collect();
    if line.chars().count() > 160 {
        summary.push_str("...");
    }
    Some(summary)
}
