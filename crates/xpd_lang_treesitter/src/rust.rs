//! Rust module declarations and imports resolved in the enclosing Cargo target.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use ast_grep_language::{LanguageExt, SupportLang};
use xpd_graph::{
    ExtractContext, GraphLanguage, ImportEdge, ImportScope, LanguageBackend, ModuleGraphFacts,
};

use crate::{Node, ancestors, facts, normalized};

pub struct RustBackend;

impl LanguageBackend for RustBackend {
    fn language(&self) -> GraphLanguage {
        GraphLanguage::Rust
    }

    fn supports_path(&self, path: &Path) -> bool {
        path.extension().is_some_and(|ext| ext == "rs")
    }

    fn extract_facts(&self, ctx: &ExtractContext<'_>) -> Option<ModuleGraphFacts> {
        let module = self.extract_module(ctx)?;
        resolve_rust_workspace(vec![module], ctx.path_exists, ctx.read_file).pop()
    }
}

/// A surveyed Rust file with its own imports resolved. Parent path attributes can change
/// those imports when [`resolve_rust_workspace`] combines the files.
pub struct RustWorkspaceModule {
    facts: ModuleGraphFacts,
    target: PathBuf,
    imports: Vec<RustImport>,
    overrides: Overrides,
}

type Overrides = BTreeMap<String, PathBuf>;

impl RustBackend {
    /// Parses one source without opening other source files.
    pub fn extract_module(&self, ctx: &ExtractContext<'_>) -> Option<RustWorkspaceModule> {
        if !self.supports_path(ctx.absolute) {
            return None;
        }
        let mut target = target_dir(ctx)?;
        let (module, is_root) = module_path(ctx.absolute.strip_prefix(&target).ok()?);
        let parsed = SupportLang::Rust.ast_grep(ctx.text);
        let root = parsed.root();
        let mut result = facts(ctx, self.language(), &root);
        result.entry_points.is_root = is_root;
        let scope = if is_root && module != "crate" {
            ctx.absolute.parent()?.clone_into(&mut target);
            "crate"
        } else {
            &module
        };
        let (imports, overrides) = collect_imports(&root, ctx.absolute, scope, true);
        let resolver = Resolver {
            target: &target,
            path_exists: ctx.path_exists,
            overrides: &overrides,
        };
        result.imports = resolver.resolve(&imports, ctx.absolute, scope);
        result.module_name = Some(module);
        Some(RustWorkspaceModule {
            facts: result,
            target,
            imports,
            overrides,
        })
    }
}

/// Resolves parent declarations once per snapshot. Only files without surveyed importers
/// can be orphans. Surveyed source takes precedence over a stale copy on disk.
pub fn resolve_rust_workspace(
    mut modules: Vec<RustWorkspaceModule>,
    path_exists: &dyn Fn(&Path) -> bool,
    read_file: &dyn Fn(&Path) -> Option<String>,
) -> Vec<ModuleGraphFacts> {
    let mut parents: HashMap<_, _> = modules
        .iter()
        .map(|module| {
            (
                module.facts.file.clone(),
                Parent {
                    overrides: module.overrides.clone(),
                    children: HashSet::new(),
                },
            )
        })
        .collect();
    if parents.values().any(|parent| !parent.overrides.is_empty()) {
        apply_parent_paths(&mut modules, &parents, path_exists);
    }
    let imported: HashSet<_> = modules
        .iter()
        .flat_map(|m| m.facts.imports.iter().map(|edge| edge.target.as_path()))
        .collect();
    let mut external_paths = false;
    let mut declared = Vec::new();
    for (index, module) in modules.iter().enumerate() {
        let file = &module.facts.file;
        if module.facts.entry_points.is_root || imported.contains(file.as_path()) {
            continue;
        }
        for parent in parent_candidates(file, &module.target) {
            let parent = parents.entry(parent).or_insert_with_key(|path| {
                let Some(source) = read_file(path) else {
                    return Parent::default();
                };
                let info = Parent::parse(&source, path, &module.target, path_exists);
                external_paths |= !info.overrides.is_empty();
                info
            });
            if parent.children.contains(file) {
                declared.push(index);
            }
        }
    }
    if external_paths {
        apply_parent_paths(&mut modules, &parents, path_exists);
    }
    for index in declared {
        modules[index].facts.suppress_orphan = true;
    }
    modules.into_iter().map(|module| module.facts).collect()
}

fn apply_parent_paths(
    modules: &mut [RustWorkspaceModule],
    parents: &HashMap<PathBuf, Parent>,
    path_exists: &dyn Fn(&Path) -> bool,
) {
    for module in modules {
        if module.facts.entry_points.is_root || module.imports.is_empty() {
            continue;
        }
        let file = &module.facts.file;
        let mut inherited = Overrides::new();
        for path in parent_candidates(file, &module.target) {
            if let Some(parent) = parents.get(&path) {
                inherited.extend(parent.overrides.clone());
            }
        }
        if inherited.is_empty() {
            continue;
        }
        inherited.extend(module.overrides.clone());
        let resolver = Resolver {
            target: &module.target,
            path_exists,
            overrides: &inherited,
        };
        let scope = module
            .facts
            .module_name
            .as_deref()
            .expect("Rust module name");
        module.facts.imports = resolver.resolve(&module.imports, file, scope);
    }
}

#[derive(Default)]
struct Parent {
    overrides: Overrides,
    children: HashSet<PathBuf>,
}

impl Parent {
    fn parse(
        source: &str,
        file: &Path,
        target: &Path,
        path_exists: &dyn Fn(&Path) -> bool,
    ) -> Self {
        let (module, _) = module_path(file.strip_prefix(target).expect("parent inside target"));
        let parsed = SupportLang::Rust.ast_grep(source);
        let (declarations, overrides) = collect_imports(&parsed.root(), file, &module, false);
        let resolver = Resolver {
            target,
            path_exists,
            overrides: &overrides,
        };
        let children = declarations
            .iter()
            .filter_map(|decl| resolver.module_file(&decl.path))
            .collect();
        Self {
            overrides,
            children,
        }
    }
}

fn parent_candidates<'a>(child: &'a Path, target: &'a Path) -> impl Iterator<Item = PathBuf> + 'a {
    let mut dir = child.parent().unwrap_or(child);
    if child.ends_with("mod.rs") {
        dir = dir.parent().unwrap_or(dir);
    }
    let candidates = [
        dir.join("mod.rs"),
        dir.join("lib.rs"),
        dir.join("main.rs"),
        dir.with_extension("rs"),
    ];
    let outer = dir.parent().into_iter().flat_map(|parent| {
        [
            parent.join("lib.rs"),
            parent.join("main.rs"),
            parent.join("mod.rs"),
            parent.with_extension("rs"),
        ]
    });
    candidates
        .into_iter()
        .chain(outer)
        .filter(move |file| file != child && file.starts_with(target))
}

fn target_dir(ctx: &ExtractContext<'_>) -> Option<PathBuf> {
    let root = ancestors(ctx)
        .find(|dir| (ctx.path_exists)(&dir.join("Cargo.toml")))
        .or_else(|| {
            ancestors(ctx)
                .find(|dir| dir.ends_with("src") && Some(*dir) != ctx.workspace_root)
                .and_then(Path::parent)
        })
        .or(ctx.workspace_root)
        .or_else(|| ctx.absolute.parent())?;
    for group in ["src/bin", "examples", "tests", "benches"] {
        let group = root.join(group);
        if let Ok(relative) = ctx.absolute.parent()?.strip_prefix(&group)
            && let Some(name) = relative.components().next()
        {
            let target = group.join(name);
            if (ctx.path_exists)(&target.join("main.rs")) {
                return Some(target);
            }
        }
    }
    Some(root.to_owned())
}

fn module_path(relative: &Path) -> (String, bool) {
    let path = relative.strip_prefix("src").unwrap_or(relative);
    let path = path.to_string_lossy().replace('\\', "/");
    match path.as_str() {
        "lib.rs" | "main.rs" => return ("crate".into(), true),
        "build.rs" => return ("crate::build".into(), true),
        _ => {}
    }
    let stem = path
        .strip_suffix("/mod.rs")
        .or_else(|| path.strip_suffix(".rs"))
        .unwrap_or(&path);
    if let Some((group @ ("bin" | "examples" | "tests" | "benches"), name)) = stem.split_once('/')
        && !name.contains('/')
        && path.matches('/').count() == 1
    {
        return (format!("{group}::{name}"), true);
    }
    (format!("crate::{}", stem.replace('/', "::")), false)
}

struct RustImport {
    path: String,
    bound: String,
    line: usize,
    scope: ImportScope,
    declaration: bool,
}

fn collect_imports(
    root: &Node<'_>,
    file: &Path,
    module: &str,
    include_uses: bool,
) -> (Vec<RustImport>, Overrides) {
    let mut imports = Vec::new();
    let mut overrides = Overrides::new();
    for item in root.dfs().filter(|n| match n.kind().as_ref() {
        "mod_item" => n.field("body").is_none(),
        "use_declaration" => include_uses,
        _ => false,
    }) {
        let (scope_path, scope) = enclosing_scope(&item, module);
        let line = item.start_pos().line() + 1;
        if item.kind() == "mod_item" {
            let Some(name) = item.field("name") else {
                continue;
            };
            let bound = name.text().into_owned();
            let path = format!("{scope_path}::{bound}");
            if let Some(dir) = file.parent()
                && let Some(attr) = attributes(&item).find_map(|attr| path_attribute(&attr))
            {
                overrides.insert(path.clone(), normalized(&dir.join(attr)));
            }
            imports.push(RustImport {
                path,
                bound,
                line,
                scope,
                declaration: true,
            });
        } else if let Some(arg) = item.field("argument") {
            expand_use(&arg, "", &mut |path, alias| {
                if let Some(absolute) = absolute_use(&scope_path, path) {
                    let bound = alias.unwrap_or_else(|| path.rsplit("::").next().unwrap_or(path));
                    imports.push(RustImport {
                        path: absolute,
                        bound: bound.to_owned(),
                        line,
                        scope,
                        declaration: false,
                    });
                }
            });
        }
    }
    (imports, overrides)
}

struct Resolver<'a> {
    path_exists: &'a dyn Fn(&Path) -> bool,
    target: &'a Path,
    overrides: &'a Overrides,
}

impl Resolver<'_> {
    fn module_file(&self, module: &str) -> Option<PathBuf> {
        if let Some(path) = self.overrides.get(module) {
            return (self.path_exists)(path).then(|| path.clone());
        }
        let relative: PathBuf = module.strip_prefix("crate::")?.split("::").collect();
        for base in [self.target.join("src"), self.target.to_owned()] {
            let stem = base.join(&relative);
            for file in [stem.with_extension("rs"), stem.join("mod.rs")] {
                if (self.path_exists)(&file) {
                    return Some(file);
                }
            }
        }
        None
    }

    fn resolve(&self, imports: &[RustImport], file: &Path, module: &str) -> Vec<ImportEdge> {
        imports
            .iter()
            .filter_map(|import| {
                let mut candidate = import.path.as_str();
                let target = loop {
                    if !import.declaration
                        && (candidate == module || is_ancestor(candidate, module))
                    {
                        return None;
                    }
                    if let Some(target) = self.module_file(candidate) {
                        break target;
                    }
                    if import.declaration {
                        return None;
                    }
                    candidate = candidate.rsplit_once("::")?.0;
                };
                (target != file).then(|| ImportEdge {
                    target,
                    name: (candidate != import.path)
                        .then(|| import.path.rsplit("::").next().unwrap().to_owned()),
                    bound: import.bound.clone(),
                    line: import.line,
                    scope: import.scope,
                })
            })
            .collect()
    }
}

fn is_ancestor(ancestor: &str, module: &str) -> bool {
    module
        .strip_prefix(ancestor)
        .is_some_and(|rest| rest.starts_with("::"))
}

fn attributes<'t>(item: &Node<'t>) -> impl Iterator<Item = Node<'t>> {
    std::iter::successors(item.prev(), Node::prev)
        .take_while(|node| {
            matches!(
                node.kind().as_ref(),
                "line_comment" | "block_comment" | "attribute_item"
            )
        })
        .filter(|node| node.kind() == "attribute_item")
}

fn path_attribute(attr: &Node<'_>) -> Option<String> {
    let text = attr.text();
    let inner = text.strip_prefix("#[")?.strip_suffix(']')?.trim();
    let value = inner.strip_prefix("path")?.trim().strip_prefix('=')?.trim();
    serde_json::from_str(value).ok()
}

fn requires_test(expr: &str) -> bool {
    if expr == "test" {
        return true;
    }
    let Some(args) = expr.strip_prefix("all(").and_then(|s| s.strip_suffix(')')) else {
        return false;
    };
    let mut depth = 0usize;
    args.split(|c| {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        c == ',' && depth == 0
    })
    .any(requires_test)
}

fn is_cfg_test_attr(attr: &Node<'_>) -> bool {
    let compact = attr.text().replace(char::is_whitespace, "");
    compact
        .strip_prefix("#[cfg(")
        .or_else(|| compact.strip_prefix("#![cfg("))
        .and_then(|s| s.strip_suffix(")]"))
        .is_some_and(requires_test)
}

fn has_inner_cfg_test(container: &Node<'_>) -> bool {
    container
        .children()
        .any(|child| child.kind() == "inner_attribute_item" && is_cfg_test_attr(&child))
}

fn enclosing_scope(item: &Node<'_>, module: &str) -> (String, ImportScope) {
    let mut names = Vec::new();
    let mut scope = ImportScope::TopLevel;
    for owner in std::iter::once(item.clone()).chain(item.ancestors()) {
        if owner.kind() == "mod_item"
            && owner.node_id() != item.node_id()
            && let Some(name) = owner.field("name")
        {
            names.push(name.text().into_owned());
        }
        if attributes(&owner).any(|attr| is_cfg_test_attr(&attr))
            || has_inner_cfg_test(&owner)
            || owner
                .field("body")
                .is_some_and(|body| has_inner_cfg_test(&body))
        {
            scope = ImportScope::Deferred;
        }
    }
    let mut path = module.to_owned();
    for name in names.iter().rev() {
        path.push_str("::");
        path.push_str(name);
    }
    (path, scope)
}

fn expand_use(node: &Node<'_>, prefix: &str, emit: &mut impl FnMut(&str, Option<&str>)) {
    let join = |text: &str| {
        let clean = text.replace(char::is_whitespace, "");
        let suffix = clean.trim_matches(':');
        match (prefix, suffix) {
            ("", _) => suffix.to_owned(),
            (_, "self" | "") => prefix.to_owned(),
            _ => format!("{prefix}::{suffix}"),
        }
    };
    match node.kind().as_ref() {
        "use_list" => {
            for child in node.named_children() {
                expand_use(&child, prefix, emit);
            }
        }
        "scoped_use_list" => {
            if let Some(list) = node.field("list") {
                let base = node
                    .field("path")
                    .map_or_else(|| prefix.to_owned(), |path| join(&path.text()));
                expand_use(&list, &base, emit);
            }
        }
        "use_as_clause" => {
            if let (Some(path), Some(alias)) = (node.field("path"), node.field("alias")) {
                emit(&join(&path.text()), Some(&alias.text()));
            }
        }
        "use_wildcard" => emit(&join(node.text().trim_end_matches('*')), Some("*")),
        "scoped_identifier" | "identifier" | "crate" | "super" | "self" => {
            emit(&join(&node.text()), None);
        }
        _ => {}
    }
}

fn absolute_use(scope: &str, path: &str) -> Option<String> {
    let mut parts = path.split("::").peekable();
    let mut base = match *parts.peek()? {
        "crate" => return Some(path.to_owned()),
        "self" => {
            parts.next();
            scope
        }
        "super" => scope,
        _ => return None,
    };
    while parts.next_if_eq(&"super").is_some() {
        base = base.rsplit_once("::")?.0;
    }
    Some(
        std::iter::once(base)
            .chain(parts)
            .collect::<Vec<_>>()
            .join("::"),
    )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn extract(name: &str, text: &str) -> RustWorkspaceModule {
        RustBackend
            .extract_module(&ExtractContext {
                shown: name,
                tracked: Some(name),
                absolute: &Path::new("/app/src").join(name),
                text,
                workspace_root: Some(Path::new("/app")),
                path_exists: &exists,
                read_file: &|_| panic!("per-file extraction must not read parents"),
            })
            .unwrap()
    }

    fn exists(path: &Path) -> bool {
        matches!(
            path.to_str().unwrap(),
            "/app/Cargo.toml" | "/app/src/a.rs" | "/app/src/b.rs" | "/app/src/custom.rs"
        )
    }

    #[test]
    fn unsurveyed_parent_is_read_once_and_only_mod_declares_a_child() {
        let reads = RefCell::new(HashSet::new());
        let modules = resolve_rust_workspace(
            vec![extract("a.rs", ""), extract("b.rs", "")],
            &exists,
            &|path| {
                assert!(reads.borrow_mut().insert(path.to_owned()));
                path.ends_with("lib.rs")
                    .then(|| "mod a; use crate::b;".to_owned())
            },
        );
        assert!(modules[0].suppress_orphan);
        assert!(!modules[1].suppress_orphan);
    }

    #[test]
    fn surveyed_declarations_and_uses_need_no_disk_reads() {
        let modules = resolve_rust_workspace(
            vec![
                extract("lib.rs", r#"#[path = "custom.rs"] mod mapped; mod a;"#),
                extract("a.rs", "use crate::mapped::run; use crate::b;"),
                extract("custom.rs", "use crate::a;"),
                extract("b.rs", ""),
            ],
            &exists,
            &|_| panic!("the survey contains every importer"),
        );
        assert_eq!(modules[1].imports[0].target, modules[2].file);
        assert_eq!(modules[1].imports[0].name.as_deref(), Some("run"));
        assert_eq!(modules[1].imports[1].target, modules[3].file);
    }
}
