//! Rust module declarations and imports resolved in the enclosing Cargo target.

use std::collections::BTreeMap;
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
        if !self.supports_path(ctx.absolute) {
            return None;
        }
        let target = target_dir(ctx)?;
        let (module, is_root) = module_path(ctx.absolute.strip_prefix(&target).ok()?);
        let parsed = SupportLang::Rust.ast_grep(ctx.text);
        let mut result = facts(ctx, self.language(), &parsed.root());
        result.entry_points.is_root = is_root;
        let (base, scope) = if is_root && module != "crate" {
            (ctx.absolute.parent()?, "crate")
        } else {
            (target.as_path(), module.as_str())
        };
        let mut resolver = Resolver {
            ctx,
            target: base,
            overrides: BTreeMap::new(),
        };
        result.suppress_orphan = !is_root && resolver.declared_by_parent();
        resolver.record_paths(&parsed.root(), ctx.absolute, scope);
        result.imports = resolver.imports(&parsed.root(), ctx.absolute, scope);
        result.module_name = Some(module);
        Some(result)
    }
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

struct Resolver<'a> {
    ctx: &'a ExtractContext<'a>,
    target: &'a Path,
    overrides: BTreeMap<String, PathBuf>,
}

impl Resolver<'_> {
    fn record_paths(&mut self, root: &Node<'_>, file: &Path, module: &str) {
        let Some(dir) = file.parent() else { return };
        for item in root
            .dfs()
            .filter(|n| n.kind() == "mod_item" && n.field("body").is_none())
        {
            if let Some(path) = attributes(&item).find_map(|attr| path_attribute(&attr))
                && let Some(name) = item.field("name")
            {
                let (scope, _) = enclosing_scope(&item, module);
                self.overrides.insert(
                    format!("{scope}::{}", name.text()),
                    normalized(&dir.join(path)),
                );
            }
        }
    }

    fn module_file(&self, module: &str) -> Option<PathBuf> {
        if let Some(path) = self.overrides.get(module) {
            return (self.ctx.path_exists)(path).then(|| path.clone());
        }
        let relative: PathBuf = module.strip_prefix("crate::")?.split("::").collect();
        for base in [self.target.join("src"), self.target.to_owned()] {
            let stem = base.join(&relative);
            for file in [stem.with_extension("rs"), stem.join("mod.rs")] {
                if (self.ctx.path_exists)(&file) {
                    return Some(file);
                }
            }
        }
        None
    }

    fn declared_by_parent(&mut self) -> bool {
        let child = self.ctx.absolute;
        let Some(mut dir) = child.parent() else {
            return false;
        };
        if child.ends_with("mod.rs") {
            dir = dir.parent().unwrap_or(dir);
        }
        let mut candidates = vec![
            dir.join("mod.rs"),
            dir.join("lib.rs"),
            dir.join("main.rs"),
            dir.with_extension("rs"),
        ];
        if let Some(parent) = dir.parent() {
            candidates.extend([
                parent.join("lib.rs"),
                parent.join("main.rs"),
                parent.join("mod.rs"),
                parent.with_extension("rs"),
            ]);
        }
        let mut declared = false;
        for file in candidates {
            let Ok(relative) = file.strip_prefix(self.target) else {
                continue;
            };
            if file == child {
                continue;
            }
            let Some(text) = (self.ctx.read_file)(&file) else {
                continue;
            };
            let (module, _) = module_path(relative);
            let parsed = SupportLang::Rust.ast_grep(&text);
            self.record_paths(&parsed.root(), &file, &module);
            if !declared {
                declared = self
                    .imports(&parsed.root(), &file, &module)
                    .iter()
                    .any(|edge| edge.target == child);
            }
        }
        declared
    }

    fn imports(&self, root: &Node<'_>, file: &Path, module: &str) -> Vec<ImportEdge> {
        let mut imports = Vec::new();
        for item in root
            .dfs()
            .filter(|n| matches!(n.kind().as_ref(), "mod_item" | "use_declaration"))
        {
            let (scope_path, scope) = enclosing_scope(&item, module);
            let line = item.start_pos().line() + 1;
            if item.kind() == "mod_item" {
                if item.field("body").is_some() {
                    continue;
                }
                let Some(name) = item.field("name") else {
                    continue;
                };
                let bound = name.text().into_owned();
                if let Some(target) = self.module_file(&format!("{scope_path}::{bound}"))
                    && target != file
                {
                    imports.push(ImportEdge {
                        target,
                        name: None,
                        bound,
                        line,
                        scope,
                    });
                }
            } else if let Some(arg) = item.field("argument") {
                expand_use(&arg, "", &mut |path, alias| {
                    let Some(absolute) = absolute_use(&scope_path, path) else {
                        return;
                    };
                    let mut candidate = absolute.as_str();
                    while let Some((parent, _)) = candidate.rsplit_once("::") {
                        if candidate == module || is_ancestor(candidate, module) {
                            break;
                        }
                        if let Some(target) = self.module_file(candidate) {
                            if target != file {
                                let last = path.rsplit("::").next().unwrap_or(path);
                                imports.push(ImportEdge {
                                    target,
                                    name: (candidate != absolute).then(|| last.to_owned()),
                                    bound: alias.unwrap_or(last).to_owned(),
                                    line,
                                    scope,
                                });
                            }
                            break;
                        }
                        candidate = parent;
                    }
                });
            }
        }
        imports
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
