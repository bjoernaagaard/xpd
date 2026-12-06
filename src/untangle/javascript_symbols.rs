//! Per-file JavaScript and TypeScript symbol and reachability analysis.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::javascript;
use crate::syntax::{Node, Root};

use super::symbol_reach;
use super::{Finding, UntangleKind};

/// Intent classification for a JavaScript or TypeScript file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum JsZone {
    Production,
    Test,
    GeneratedOrVendor,
    ConfigOrScript,
    Declaration,
}

/// How a JS/TS module exports symbols.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum ExportSurface {
    /// No exports (script or side-effect module).
    None,
    /// Only re-exports from other modules without local definitions.
    Facade,
    /// Exports locally defined symbols (possibly alongside re-exports).
    Regular,
}

/// How a top-level JavaScript or TypeScript definition is exposed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum ExportKind {
    Private,
    Named,
    Default,
}

/// Whether a top-level declaration carries a decorator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decoration {
    Plain,
    Decorated,
}

/// A top-level function, class, interface, type alias, or enum declaration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct JsDefinition {
    pub(super) name: String,
    pub(super) line: usize,
    pub(super) exported: ExportKind,
    pub(super) export_names: Vec<String>,
    pub(super) decorated: bool,
    pub(super) references: HashSet<String>,
}

/// Per-file symbol and structural facts extracted from one JS/TS module.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct JsFileFacts {
    pub(super) zone: JsZone,
    pub(super) has_shebang: bool,
    pub(super) export_surface: ExportSurface,
    pub(super) uses_dynamic_glob: bool,
    pub(super) exports_all_from: Vec<String>,
    pub(super) opaque_namespace_imports: Vec<String>,
    pub(super) definitions: Vec<JsDefinition>,
    pub(super) top_level_mentions: HashSet<String>,
    pub(super) mentions: HashMap<String, usize>,
    pub(super) quoted: HashSet<String>,
}

/// Framework-managed export names that may be invoked externally without direct imports.
const FRAMEWORK_EXPORTS: &[&str] = &[
    "default",
    "main",
    "handler",
    "GET",
    "POST",
    "PUT",
    "PATCH",
    "DELETE",
    "HEAD",
    "OPTIONS",
    "loader",
    "action",
    "clientLoader",
    "clientAction",
    "meta",
    "links",
    "headers",
    "middleware",
    "config",
    "runtime",
    "dynamic",
    "revalidate",
    "fetchCache",
    "preferredRegion",
    "maxDuration",
    "metadata",
    "viewport",
    "generateMetadata",
    "generateStaticParams",
    "generateViewport",
    "generateSitemaps",
    "getServerSideProps",
    "getStaticProps",
    "getStaticPaths",
    "ErrorBoundary",
    "HydrateFallback",
    "handle",
    "shouldRevalidate",
    "register",
    "onRequestError",
    "load",
    "actions",
    "entries",
    "prerender",
    "ssr",
    "csr",
    "trailingSlash",
];

/// Classifies `path` into a JS/TS intent zone.
pub(super) fn classify_js_zone(path: &Path) -> JsZone {
    let name = path
        .file_name()
        .and_then(|part| part.to_str())
        .unwrap_or("");
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".d.ts") || lower.ends_with(".d.mts") || lower.ends_with(".d.cts") {
        return JsZone::Declaration;
    }
    let has_dir = |names: &[&str]| {
        path.components()
            .filter_map(|part| part.as_os_str().to_str())
            .any(|part| names.contains(&part))
    };
    if has_dir(&[
        "vendor",
        "third_party",
        "vendored",
        "generated",
        "__generated__",
        "dist",
        "build",
        ".next",
        ".nuxt",
        ".svelte-kit",
        "out",
        "migrations",
        "node_modules",
    ]) || lower.ends_with(".generated.ts")
        || lower.ends_with(".generated.js")
        || lower.ends_with(".gen.ts")
        || lower.ends_with(".gen.js")
        || lower.ends_with(".pb.ts")
        || lower.ends_with(".pb.js")
        || lower.ends_with("_pb.js")
        || lower.ends_with("_pb.ts")
    {
        return JsZone::GeneratedOrVendor;
    }
    if javascript::is_test_file(path)
        || lower.contains(".stories.")
        || lower.contains(".story.")
        || lower.contains(".bench.")
        || has_dir(&[
            "fixtures",
            "mocks",
            "__mocks__",
            "stories",
            "e2e",
            "cypress",
            "playwright",
            "benchmarks",
            "testdata",
            "snapshots",
        ])
    {
        return JsZone::Test;
    }
    if lower.contains(".config.")
        || lower.contains(".run.")
        || lower.starts_with(".eslintrc")
        || lower.starts_with(".prettierrc")
        || lower.starts_with("gulpfile.")
        || lower.starts_with("gruntfile.")
        || lower.starts_with("knexfile.")
        || has_dir(&["scripts", "bin", "tools", "examples", "docs"])
    {
        return JsZone::ConfigOrScript;
    }
    JsZone::Production
}

/// Whether `path` is a barrel `index.*` file.
pub(super) fn is_index_module(path: &Path) -> bool {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| stem == "index")
}

/// Whether `path` follows a conventional application, CLI, worker, or framework route entrypoint.
pub(super) fn is_conventional_entrypoint(path: &Path) -> bool {
    if is_index_module(path) {
        return true;
    }
    let stem = path
        .file_stem()
        .and_then(|part| part.to_str())
        .unwrap_or("");
    let lower = stem.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "main"
            | "app"
            | "server"
            | "cli"
            | "worker"
            | "sw"
            | "service-worker"
            | "instrumentation"
            | "middleware"
            | "register"
            | "preload"
            | "env"
            | "global"
            | "vite-env"
            | "page"
            | "layout"
            | "route"
            | "loading"
            | "error"
            | "not-found"
            | "template"
            | "default"
            | "global-error"
            | "opengraph-image"
            | "sitemap"
            | "robots"
            | "icon"
            | "hooks.server"
            | "hooks.client"
    ) || lower.starts_with("entry")
        || lower.starts_with("polyfill")
        || lower.starts_with("+page")
        || lower.starts_with("+layout")
        || lower.starts_with("+server")
        || lower.starts_with("+error")
        || lower.starts_with('_')
    {
        return true;
    }
    path.components()
        .filter_map(|part| part.as_os_str().to_str())
        .any(|dir| {
            matches!(
                dir,
                "pages" | "routes" | "api" | "functions" | "netlify" | "supabase"
            )
        })
}

struct TopLevelBuilder {
    owned_names: HashSet<String>,
    definitions: Vec<JsDefinition>,
    top_level_mentions: HashSet<String>,
    exports_all_from: Vec<String>,
    local_named_exports: Vec<(String, String)>,
    local_default_exports: HashSet<String>,
    namespace_bindings: HashMap<String, String>,
    imported_bindings: HashSet<String>,
    has_any_export: bool,
    has_reexport: bool,
    only_facade_items: bool,
}

impl TopLevelBuilder {
    fn new() -> Self {
        Self {
            owned_names: HashSet::new(),
            definitions: Vec::new(),
            top_level_mentions: HashSet::new(),
            exports_all_from: Vec::new(),
            local_named_exports: Vec::new(),
            local_default_exports: HashSet::new(),
            namespace_bindings: HashMap::new(),
            imported_bindings: HashSet::new(),
            has_any_export: false,
            has_reexport: false,
            only_facade_items: true,
        }
    }

    fn visit_program(&mut self, program: &Node<'_>) {
        let mut pending_decorator = false;
        for child in program.children() {
            let kind = child.kind();
            match kind.as_ref() {
                "comment" | "hash_bang_line" | "empty_statement" => continue,
                "decorator" => {
                    pending_decorator = true;
                    continue;
                }
                _ if !child.is_named() => continue,
                _ => {}
            }
            let decoration = if std::mem::take(&mut pending_decorator)
                || child.children().any(|node| node.kind() == "decorator")
            {
                Decoration::Decorated
            } else {
                Decoration::Plain
            };
            self.visit_top_item(&child, decoration);
        }
    }

    fn visit_top_item(&mut self, child: &Node<'_>, decoration: Decoration) {
        match child.kind().as_ref() {
            "import_statement" => {
                record_namespace_import(child, &mut self.namespace_bindings);
                record_imported_bindings(child, &mut self.imported_bindings);
            }
            "export_statement" => self.visit_export_statement(child, decoration),
            "function_declaration"
            | "generator_function_declaration"
            | "class_declaration"
            | "abstract_class_declaration"
            | "interface_declaration"
            | "type_alias_declaration"
            | "enum_declaration"
            | "lexical_declaration"
            | "variable_declaration" => {
                self.only_facade_items = false;
                record_cjs_namespace_require(child, &mut self.namespace_bindings);
                self.record_declaration(child, ExportKind::Private, decoration);
            }
            "expression_statement" => {
                let is_directive = child
                    .named_children()
                    .next()
                    .is_some_and(|expr| expr.kind() == "string");
                if !is_directive {
                    self.only_facade_items = false;
                    if is_commonjs_export_statement(child) {
                        self.has_any_export = true;
                    }
                    collect_symbol_refs(child, None, &mut self.top_level_mentions);
                }
            }
            _ => {
                self.only_facade_items = false;
                collect_symbol_refs(child, None, &mut self.top_level_mentions);
            }
        }
    }

    fn visit_export_statement(&mut self, child: &Node<'_>, decoration: Decoration) {
        self.has_any_export = true;
        let has_default = child.children().any(|node| node.kind() == "default");
        if let Some(source) = child
            .field("source")
            .and_then(|node| javascript::string_literal(&node))
        {
            self.has_reexport = true;
            if child
                .children()
                .any(|node| node.kind() == "*" || node.kind() == "namespace_export")
            {
                self.exports_all_from.push(source);
            }
            return;
        }
        if let Some(decl) = child.field("declaration") {
            self.only_facade_items = false;
            let export_kind = if has_default {
                ExportKind::Default
            } else {
                ExportKind::Named
            };
            let decl_decoration = if decoration == Decoration::Decorated
                || decl.children().any(|node| node.kind() == "decorator")
            {
                Decoration::Decorated
            } else {
                Decoration::Plain
            };
            self.record_declaration(&decl, export_kind, decl_decoration);
        } else if let Some(clause) = child
            .named_children()
            .find(|node| node.kind() == "export_clause")
        {
            self.has_reexport = true;
            for specifier in clause.named_children() {
                if specifier.kind() != "export_specifier" {
                    continue;
                }
                let Some(local) = specifier.field("name") else {
                    continue;
                };
                let local_name = local.text().into_owned();
                let exported_name = specifier
                    .field("alias")
                    .map_or_else(|| local_name.clone(), |alias| alias.text().into_owned());
                if exported_name == "default" {
                    self.local_default_exports.insert(local_name);
                } else {
                    self.local_named_exports.push((local_name, exported_name));
                }
            }
        } else if let Some(value) = child.field("value") {
            if has_default && value.kind() == "identifier" {
                self.has_reexport = true;
                self.local_default_exports.insert(value.text().into_owned());
            } else {
                self.only_facade_items = false;
                collect_symbol_refs(&value, None, &mut self.top_level_mentions);
            }
        } else {
            self.only_facade_items = false;
            collect_symbol_refs(child, None, &mut self.top_level_mentions);
        }
    }

    fn record_declaration(
        &mut self,
        node: &Node<'_>,
        exported: ExportKind,
        decoration: Decoration,
    ) {
        match node.kind().as_ref() {
            "function_declaration"
            | "generator_function_declaration"
            | "class_declaration"
            | "abstract_class_declaration"
            | "interface_declaration"
            | "type_alias_declaration"
            | "enum_declaration" => self.record_named_declaration(node, exported, decoration),
            "lexical_declaration" | "variable_declaration" => {
                self.record_variable_declaration(node, exported, decoration);
            }
            _ => collect_symbol_refs(node, None, &mut self.top_level_mentions),
        }
    }

    fn record_named_declaration(
        &mut self,
        node: &Node<'_>,
        exported: ExportKind,
        decoration: Decoration,
    ) {
        let Some(name_node) = node.field("name") else {
            collect_symbol_refs(node, None, &mut self.top_level_mentions);
            return;
        };
        let name = name_node.text().into_owned();
        self.owned_names.insert(name.clone());
        let mut references = HashSet::new();
        collect_symbol_refs(node, Some(name_node.node_id()), &mut references);
        let export_names = if exported == ExportKind::Named {
            vec![name.clone()]
        } else {
            Vec::new()
        };
        self.definitions.push(JsDefinition {
            name,
            line: name_node.start_pos().line() + 1,
            exported,
            export_names,
            decorated: decoration == Decoration::Decorated,
            references,
        });
    }

    fn record_variable_declaration(
        &mut self,
        node: &Node<'_>,
        exported: ExportKind,
        decoration: Decoration,
    ) {
        for declarator in node.named_children() {
            if declarator.kind() != "variable_declarator" {
                continue;
            }
            let Some(name_node) = declarator.field("name") else {
                continue;
            };
            javascript::binding_names(&name_node, &mut |binding| {
                self.owned_names.insert(binding.text().into_owned());
            });
            let Some(value) = declarator.field("value") else {
                continue;
            };
            let is_fn_or_class = matches!(
                value.kind().as_ref(),
                "arrow_function" | "function_expression" | "generator_function" | "class"
            );
            if name_node.kind() != "identifier" || !is_fn_or_class {
                collect_symbol_refs(&declarator, None, &mut self.top_level_mentions);
                continue;
            }
            let name = name_node.text().into_owned();
            let mut references = HashSet::new();
            collect_symbol_refs(&declarator, Some(name_node.node_id()), &mut references);
            let export_names = if exported == ExportKind::Named {
                vec![name.clone()]
            } else {
                Vec::new()
            };
            self.definitions.push(JsDefinition {
                name: name.clone(),
                line: name_node.start_pos().line() + 1,
                exported,
                export_names,
                decorated: decoration == Decoration::Decorated,
                references,
            });
        }
    }

    fn apply_deferred_exports(&mut self) {
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, def) in self.definitions.iter().enumerate() {
            by_name.entry(def.name.clone()).or_default().push(idx);
        }
        for (local, exported) in std::mem::take(&mut self.local_named_exports) {
            if let Some(indices) = by_name.get(&local) {
                for &idx in indices {
                    if self.definitions[idx].exported == ExportKind::Private {
                        self.definitions[idx].exported = ExportKind::Named;
                    }
                    if !self.definitions[idx].export_names.contains(&exported) {
                        self.definitions[idx].export_names.push(exported.clone());
                    }
                }
            } else if self.owned_names.contains(&local) {
                self.top_level_mentions.insert(local);
            }
        }
        for local in std::mem::take(&mut self.local_default_exports) {
            if let Some(indices) = by_name.get(&local) {
                for &idx in indices {
                    self.definitions[idx].exported = ExportKind::Default;
                }
            } else {
                self.top_level_mentions.insert(local);
            }
        }
    }
}

/// Extracts syntax, definition, mention and facade facts from one JS/TS file.
pub(super) fn extract_facts(path: &Path, text: &str, root: &Root) -> JsFileFacts {
    let zone = classify_js_zone(path);
    let has_shebang = text.starts_with("#!");
    let program = root.root();

    let mut builder = TopLevelBuilder::new();
    builder.visit_program(&program);
    builder.apply_deferred_exports();

    let (mentions, quoted, uses_dynamic_glob, opaque_namespace_imports) =
        scan_mentions_and_dynamic_uses(&program, &builder.namespace_bindings);

    let export_surface =
        if builder.has_reexport && builder.only_facade_items && builder.owned_names.is_empty() {
            ExportSurface::Facade
        } else if builder.has_any_export {
            ExportSurface::Regular
        } else {
            ExportSurface::None
        };

    JsFileFacts {
        zone,
        has_shebang,
        export_surface,
        uses_dynamic_glob,
        exports_all_from: builder.exports_all_from,
        opaque_namespace_imports,
        definitions: builder.definitions,
        top_level_mentions: builder.top_level_mentions,
        mentions,
        quoted,
    }
}

fn scan_mentions_and_dynamic_uses(
    program: &Node<'_>,
    namespace_bindings: &HashMap<String, String>,
) -> (HashMap<String, usize>, HashSet<String>, bool, Vec<String>) {
    let mut mentions: HashMap<String, usize> = HashMap::new();
    let mut quoted = HashSet::new();
    let mut uses_dynamic_glob = false;
    let mut opaque_namespaces = std::collections::BTreeSet::new();

    for node in program.dfs() {
        match node.kind().as_ref() {
            "identifier"
            | "type_identifier"
            | "property_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern" => {
                let text = node.text();
                *mentions.entry(text.as_ref().to_owned()).or_default() += 1;
                if node.kind() == "identifier"
                    && let Some(source) = namespace_bindings.get(text.as_ref())
                    && is_opaque_namespace_use(&node)
                {
                    opaque_namespaces.insert(source.clone());
                }
            }
            "string" | "template_string" => {
                if let Some(value) = javascript::string_literal(&node)
                    && !value.is_empty()
                    && value.len() <= 160
                {
                    quoted.insert(value);
                }
            }
            "call_expression" if is_dynamic_module_loader(&node) => {
                uses_dynamic_glob = true;
            }
            _ => {}
        }
    }

    (
        mentions,
        quoted,
        uses_dynamic_glob,
        opaque_namespaces.into_iter().collect(),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NamedExportCheck {
    Skip,
    Check,
}

/// Computes `unreferenced` and `test-only-helper` findings across surveyed JS/TS modules,
/// incorporating repo-wide identifier mentions from JS/TS files outside the surveyed subpath.
pub(super) fn symbol_findings(
    modules: &[super::javascript_graph::Module],
    importers: &[Vec<usize>],
    entrypoints: &HashSet<usize>,
    star_reexported: &HashSet<usize>,
    opaque_imported: &HashSet<usize>,
    tree: crate::ledger::Tree<'_>,
) -> Vec<Finding> {
    let surveyed: HashSet<&std::path::Path> =
        modules.iter().map(|module| module.path.as_path()).collect();
    let (ext_prod, ext_test) = super::symbol_reach::repo_external_mentions(
        tree,
        &surveyed,
        |path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    matches!(
                        ext,
                        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts"
                    )
                })
        },
        |path| {
            let s = path.to_string_lossy();
            s.contains(".test.") || s.contains(".spec.") || s.contains("__tests__")
        },
    );
    let mut prod_mentions: HashMap<&str, usize> = HashMap::new();
    let mut test_mentions: HashMap<&str, usize> = HashMap::new();
    for (name, count) in &ext_prod {
        *prod_mentions.entry(name.as_str()).or_default() += count;
    }
    for (name, count) in &ext_test {
        *test_mentions.entry(name.as_str()).or_default() += count;
    }
    let mut prod_quoted: HashSet<&str> = HashSet::new();
    let mut test_quoted: HashSet<&str> = HashSet::new();
    for module in modules {
        let is_test = module.facts.zone == JsZone::Test;
        for (name, count) in &module.facts.mentions {
            if is_test {
                *test_mentions.entry(name.as_str()).or_default() += count;
            } else {
                *prod_mentions.entry(name.as_str()).or_default() += count;
            }
        }
        if is_test {
            test_quoted.extend(module.facts.quoted.iter().map(String::as_str));
        } else {
            prod_quoted.extend(module.facts.quoted.iter().map(String::as_str));
        }
    }

    let production_count = modules
        .iter()
        .filter(|module| module.facts.zone == JsZone::Production)
        .count();

    let mut findings = Vec::new();
    for (idx, module) in modules.iter().enumerate() {
        if module.facts.zone != JsZone::Production {
            continue;
        }
        let export_check = if production_count >= 2
            && !entrypoints.contains(&idx)
            && !importers[idx].is_empty()
            && !star_reexported.contains(&idx)
            && !opaque_imported.contains(&idx)
        {
            NamedExportCheck::Check
        } else {
            NamedExportCheck::Skip
        };
        collect_unreferenced_findings(
            module,
            export_check,
            &prod_mentions,
            &test_mentions,
            &prod_quoted,
            &test_quoted,
            &mut findings,
        );
    }
    findings
}

fn collect_unreferenced_findings(
    module: &super::javascript_graph::Module,
    export_check: NamedExportCheck,
    prod_mentions: &HashMap<&str, usize>,
    test_mentions: &HashMap<&str, usize>,
    prod_quoted: &HashSet<&str>,
    test_quoted: &HashSet<&str>,
    findings: &mut Vec<Finding>,
) {
    let facts = &module.facts;
    let defs = &facts.definitions;
    if defs.is_empty() {
        return;
    }

    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
    for (def_idx, def) in defs.iter().enumerate() {
        by_name.entry(def.name.as_str()).or_default().push(def_idx);
    }

    let mut prod_live = vec![false; defs.len()];
    let mut prod_queue = VecDeque::new();
    let mut direct_test_ref = vec![false; defs.len()];
    for (def_idx, def) in defs.iter().enumerate() {
        let name = def.name.as_str();
        let is_framework = FRAMEWORK_EXPORTS.contains(&name)
            || def
                .export_names
                .iter()
                .any(|exported| FRAMEWORK_EXPORTS.contains(&exported.as_str()));
        let exported_prod_root = match def.exported {
            ExportKind::Private => false,
            ExportKind::Default => true,
            ExportKind::Named => {
                export_check == NamedExportCheck::Skip
                    || is_framework
                    || def.export_names.iter().any(|exported| {
                        let total = prod_mentions.get(exported.as_str()).copied().unwrap_or(0);
                        let local = facts.mentions.get(exported.as_str()).copied().unwrap_or(0);
                        total > local || prod_quoted.contains(exported.as_str())
                    })
            }
        };
        let exported_test_ref = def.exported == ExportKind::Named
            && export_check == NamedExportCheck::Check
            && def.export_names.iter().any(|exported| {
                test_mentions.get(exported.as_str()).copied().unwrap_or(0) > 0
                    || test_quoted.contains(exported.as_str())
            });
        let prod_root = def.decorated
            || name == "main"
            || name == "_"
            || exported_prod_root
            || prod_quoted.contains(name)
            || facts.top_level_mentions.contains(name);
        if prod_root {
            prod_live[def_idx] = true;
            prod_queue.push_back(def_idx);
        } else if exported_test_ref || test_quoted.contains(name) {
            direct_test_ref[def_idx] = true;
        }
    }

    symbol_reach::propagate_name_refs(defs, js_def_refs, &by_name, &mut prod_live, &mut prod_queue);
    let mut test_live = prod_live.clone();
    let mut test_queue = VecDeque::new();
    for (def_idx, &is_test_root) in direct_test_ref.iter().enumerate() {
        if is_test_root && !test_live[def_idx] {
            test_live[def_idx] = true;
            test_queue.push_back(def_idx);
        }
    }
    symbol_reach::propagate_name_refs(defs, js_def_refs, &by_name, &mut test_live, &mut test_queue);

    for (def_idx, def) in defs.iter().enumerate() {
        if prod_live[def_idx] {
            continue;
        }
        let (kind, evidence) = if direct_test_ref[def_idx] {
            (
                UntangleKind::TestOnlyHelper,
                format!(
                    "Production export `{}` is only referenced by test files.",
                    def.name
                ),
            )
        } else if !test_live[def_idx] {
            let scope_note = match def.exported {
                ExportKind::Private => "in this module",
                ExportKind::Named | ExportKind::Default => "in the surveyed JS/TS files",
            };
            (
                UntangleKind::Unreferenced,
                format!("No live code path {scope_note} reaches `{}`.", def.name),
            )
        } else {
            continue;
        };
        symbol_reach::push_symbol_finding(
            findings,
            kind,
            module.key(),
            &module.shown,
            &def.name,
            def.line,
            evidence,
        );
    }
}

fn js_def_refs(def: &JsDefinition) -> &HashSet<String> {
    &def.references
}

fn collect_symbol_refs(node: &Node<'_>, skip_id: Option<usize>, out: &mut HashSet<String>) {
    symbol_reach::collect_identifier_refs(node, skip_id, "shorthand_property_identifier", out);
}

fn record_imported_bindings(import_stmt: &Node<'_>, out: &mut HashSet<String>) {
    for node in import_stmt.dfs() {
        match node.kind().as_ref() {
            "import_clause" => {
                for child in node.named_children() {
                    if child.kind() == "identifier" {
                        out.insert(child.text().into_owned());
                    }
                }
            }
            "namespace_import" => {
                if let Some(ident) = node.named_children().last()
                    && ident.kind() == "identifier"
                {
                    out.insert(ident.text().into_owned());
                }
            }
            "import_specifier" => {
                if let Some(local) = node.field("alias").or_else(|| node.field("name")) {
                    out.insert(local.text().into_owned());
                }
            }
            _ => {}
        }
    }
}

fn record_namespace_import(import_stmt: &Node<'_>, out: &mut HashMap<String, String>) {
    let Some(source) = import_stmt
        .field("source")
        .and_then(|node| javascript::string_literal(&node))
    else {
        return;
    };
    for node in import_stmt.dfs() {
        if node.kind() == "namespace_import"
            && let Some(ident) = node.named_children().last()
            && ident.kind() == "identifier"
        {
            out.insert(ident.text().into_owned(), source.clone());
        }
    }
}

fn record_cjs_namespace_require(decl: &Node<'_>, out: &mut HashMap<String, String>) {
    if !matches!(
        decl.kind().as_ref(),
        "lexical_declaration" | "variable_declaration"
    ) {
        return;
    }
    for declarator in decl.named_children() {
        if declarator.kind() != "variable_declarator" {
            continue;
        }
        let (Some(name), Some(value)) = (declarator.field("name"), declarator.field("value"))
        else {
            continue;
        };
        if name.kind() == "identifier"
            && value.kind() == "call_expression"
            && value
                .field("function")
                .is_some_and(|func| func.text() == "require")
            && let Some(source) = javascript::module_source(&value)
        {
            out.insert(name.text().into_owned(), source);
        }
    }
}

fn is_opaque_namespace_use(ident: &Node<'_>) -> bool {
    let Some(parent) = ident.parent() else {
        return false;
    };
    match parent.kind().as_ref() {
        "namespace_import" => false,
        "variable_declarator"
            if parent
                .field("name")
                .is_some_and(|n| n.range() == ident.range()) =>
        {
            false
        }
        "member_expression"
            if parent
                .field("object")
                .is_some_and(|obj| obj.range() == ident.range()) =>
        {
            false
        }
        _ => true,
    }
}

fn is_commonjs_export_statement(stmt: &Node<'_>) -> bool {
    let Some(expr) = stmt.named_children().next() else {
        return false;
    };
    if expr.kind() != "assignment_expression" {
        return false;
    }
    let Some(left) = expr.field("left") else {
        return false;
    };
    let text = left.text();
    text == "module.exports"
        || text.starts_with("module.exports.")
        || text.starts_with("module.exports[")
        || text.starts_with("exports.")
        || text.starts_with("exports[")
}

fn is_dynamic_module_loader(call: &Node<'_>) -> bool {
    let Some(function) = call.field("function") else {
        return false;
    };
    let text = function.text();
    if text == "import.meta.glob" || text == "require.context" {
        return true;
    }
    if matches!(text.as_ref(), "import" | "require") {
        let first_arg = javascript::call_arguments(call).next();
        return first_arg.is_some_and(|arg| javascript::string_literal(&arg).is_none());
    }
    false
}
