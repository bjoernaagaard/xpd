//! Workspace ambiguity enrichment and collision-safe cross-file symbol renaming (`generic-verb-name`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

use super::files::{ByteEdit, collect_python_files};
use super::python_workspace::{
    Edits, Sources, WorkspaceIndex, edit, identifiers, imported_name, label, literal_exports,
    project_root, reflective, top,
};
use crate::fix_plan::plan::PlanItem;
use crate::imports::{self, ImportScope};
use crate::names::{is_bound, is_parameter_name};
use crate::report::{Issue, Position, RelatedLocation};
use crate::syntax::{self, Node, Root};
use crate::zones::{EntryPoints, Zone, classify_file_zone, names_code_from_outside};

const VAGUE_DOMAIN_WORDS: &[&str] = &[
    "init", "main", "util", "utils", "helper", "helpers", "common", "misc", "base", "core", "api",
    "lib", "mod", "module", "src", "pkg", "app", "data", "item", "items", "value", "values", "raw",
    "obj", "res", "result", "out", "tmp", "temp", "test", "tests", "run", "read", "write", "load",
    "save", "get", "set", "make", "build", "check", "clean", "parse", "handle", "process", "self",
    "cls", "none", "true", "false",
];

fn imports_hamilton(tree: &Root) -> bool {
    tree.root()
        .children()
        .any(|stmt| match stmt.kind().as_ref() {
            "import_statement" => stmt
                .field_children("name")
                .any(|item| item.text().starts_with("hamilton")),
            "import_from_statement" => stmt.field("module_name").is_some_and(|m| {
                let text = m.text();
                text == "hamilton" || text.starts_with("hamilton.")
            }),
            _ => false,
        })
}

fn static_dunder_all_names(tree: &Root) -> Option<BTreeSet<String>> {
    let nodes = literal_exports(tree)?;
    nodes
        .iter()
        .map(syntax::python_string_literal)
        .collect::<Option<BTreeSet<_>>>()
}

/// Top-level public function and class definitions declared directly in `tree` (re-exports excluded).
pub(crate) fn public_top_level_definitions(tree: &Root) -> Vec<(String, usize)> {
    let explicit = static_dunder_all_names(tree);
    let mut defs = Vec::new();
    for stmt in tree.root().children() {
        let def = if stmt.kind() == "decorated_definition" {
            let Some(inner) = stmt.field("definition") else {
                continue;
            };
            inner
        } else {
            stmt
        };
        if !matches!(
            def.kind().as_ref(),
            "function_definition" | "class_definition"
        ) {
            continue;
        }
        let Some(name_node) = def.field("name") else {
            continue;
        };
        let name = name_node.text().into_owned();
        let is_public = match explicit.as_ref() {
            Some(all) => all.contains(&name),
            None => !name.starts_with('_'),
        };
        if is_public {
            defs.push((name, def.start_pos().line() + 1));
        }
    }
    defs
}

fn is_production_path(root: &Path, abs: &Path) -> bool {
    let rel = abs.strip_prefix(root).unwrap_or(abs);
    classify_file_zone(rel) == Zone::Production
}

/// Enriches `python/generic-verb-name` diagnostics with workspace public-definition collisions.
pub(crate) fn enrich_generic_verb_issues(
    root: &Path,
    files: &[PathBuf],
    sources: &[Option<String>],
    issues: &mut [Issue],
) {
    let has_generic = issues
        .iter()
        .any(|issue| issue.id.package() == "python" && issue.id.name() == "generic-verb-name");
    if !has_generic {
        return;
    }
    let canon_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut parsed: BTreeMap<PathBuf, (PathBuf, Root)> = BTreeMap::new();
    for (path, src) in files.iter().zip(sources.iter()) {
        let Some(text) = src.as_deref() else {
            continue;
        };
        if path.extension().and_then(|e| e.to_str()) != Some("py") {
            continue;
        }
        let abs = fs::canonicalize(root.join(path)).unwrap_or_else(|_| canon_root.join(path));
        parsed.insert(abs, (path.clone(), syntax::parse(text)));
    }
    let mut defs_by_name: BTreeMap<String, Vec<(PathBuf, PathBuf, usize)>> = BTreeMap::new();
    for (abs, (shown, tree)) in &parsed {
        if !is_production_path(&canon_root, abs) {
            continue;
        }
        for (name, line) in public_top_level_definitions(tree) {
            defs_by_name
                .entry(name)
                .or_default()
                .push((abs.clone(), shown.clone(), line));
        }
    }

    for issue in issues.iter_mut() {
        if issue.id.package() != "python" || issue.id.name() != "generic-verb-name" {
            continue;
        }
        let abs = fs::canonicalize(root.join(&issue.file))
            .unwrap_or_else(|_| canon_root.join(&issue.file));
        let Some((_, tree)) = parsed.get(&abs) else {
            continue;
        };
        let Some(line) = issue.position.map(|p| p.line) else {
            continue;
        };
        let Some(fn_name) = top_level_def_name_at_line(tree, line) else {
            continue;
        };
        let Some(entries) = defs_by_name.get(&fn_name) else {
            continue;
        };
        let mut others: Vec<(&PathBuf, usize)> = entries
            .iter()
            .filter(|(other_abs, _, _)| other_abs != &abs)
            .map(|(_, shown, other_line)| (shown, *other_line))
            .collect();
        if others.is_empty() {
            continue;
        }
        others.sort();
        let mut names_list = Vec::new();
        let mut related: BTreeSet<_> = issue
            .related
            .iter()
            .filter_map(|loc| Some((loc.file.clone(), loc.position?.line)))
            .collect();
        for (other_shown, other_line) in others {
            let clean = other_shown
                .to_string_lossy()
                .trim_start_matches("./")
                .to_owned();
            names_list.push(clean);
            if related.insert((other_shown.clone(), other_line)) {
                issue.related.push(RelatedLocation {
                    file: other_shown.clone(),
                    position: Some(Position {
                        line: other_line,
                        column: 1,
                    }),
                    message: format!("Also defines public `{fn_name}` in workspace"),
                });
            }
        }
        let note = format!(" Also defined publicly in {}.", names_list.join(", "));
        if !issue.message.contains(&note) {
            issue.message.push_str(&note);
        }
    }
}

fn top_level_def_name_at_line(tree: &Root, line: usize) -> Option<String> {
    let row = line.checked_sub(1)?;
    for stmt in tree.root().children() {
        let def = if stmt.kind() == "decorated_definition" {
            stmt.field("definition")?
        } else {
            stmt
        };
        if matches!(
            def.kind().as_ref(),
            "function_definition" | "class_definition"
        ) && def.start_pos().line() == row
        {
            return def.field("name").map(|n| n.text().into_owned());
        }
    }
    None
}

/// Enriches `rename-symbol` plans with workspace collisions, callers, re-exports, and suggestions.
pub(crate) fn enrich_rename_symbol_plans(root: &Path, paths: &[PathBuf], plans: &mut [PlanItem]) {
    if !plans.iter().any(|plan| plan.kind == "rename-symbol") {
        return;
    }
    let ws_root = project_root(root, paths).unwrap_or_else(|_| root.to_path_buf());
    let canon_ws = fs::canonicalize(&ws_root).unwrap_or_else(|_| ws_root.clone());
    let canon_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let Ok(py_files) = collect_python_files(&canon_ws) else {
        return;
    };
    let sources: Sources = py_files
        .into_iter()
        .filter_map(|file| {
            let text = fs::read_to_string(&file).ok()?;
            Some((file, syntax::parse(&text)))
        })
        .collect();

    let index = WorkspaceIndex::build(&sources);
    let mut defs_by_name: BTreeMap<String, Vec<(PathBuf, usize)>> = BTreeMap::new();
    for (abs, tree) in &sources {
        if !is_production_path(&canon_ws, abs) {
            continue;
        }
        for (name, line) in public_top_level_definitions(tree) {
            defs_by_name
                .entry(name)
                .or_default()
                .push((abs.clone(), line));
        }
    }

    for plan in plans.iter_mut() {
        if plan.kind != "rename-symbol" {
            continue;
        }
        let abs =
            fs::canonicalize(root.join(&plan.file)).unwrap_or_else(|_| canon_root.join(&plan.file));
        let Some(tree) = sources.get(&abs) else {
            continue;
        };
        let Some(node) = crate::fix_plan::plan::node_at_range(tree, &plan.range) else {
            continue;
        };
        if !matches!(
            node.kind().as_ref(),
            "function_definition" | "class_definition"
        ) || !top(&node)
        {
            continue;
        }
        let Some(old_name) = node.field("name").map(|n| n.text().into_owned()) else {
            continue;
        };
        let defining_module = imports::module_name(&abs, |p| sources.contains_key(p));
        let colliding: Vec<Value> = defs_by_name
            .get(&old_name)
            .into_iter()
            .flatten()
            .filter(|(other_abs, _)| other_abs != &abs)
            .map(|(other_abs, line)| {
                let rel = relative_display(&canon_root, other_abs);
                let mod_name = imports::module_name(other_abs, |p| sources.contains_key(p));
                json!({
                    "file": rel,
                    "module": mod_name,
                    "line": line,
                })
            })
            .collect();

        let (callers, re_exports, caller_words) =
            collect_caller_domain_evidence(&canon_root, &sources, &index, &abs, &old_name);
        let suggested =
            build_domain_suggestions(&abs, tree, &old_name, &caller_words, &defs_by_name);

        if let Some(obj) = plan.evidence.as_object_mut() {
            obj.insert("defining_module".to_owned(), json!(defining_module));
            obj.insert("colliding_definitions".to_owned(), json!(colliding));
            obj.insert("re_exports".to_owned(), json!(re_exports));
            obj.insert("callers".to_owned(), json!(callers));
            obj.insert("suggested_names".to_owned(), json!(suggested));
        }
    }
}

fn relative_display(root: &Path, abs: &Path) -> String {
    abs.strip_prefix(root)
        .unwrap_or(abs)
        .to_string_lossy()
        .replace('\\', "/")
}

fn collect_caller_domain_evidence(
    root: &Path,
    sources: &Sources,
    index: &WorkspaceIndex,
    def_abs: &Path,
    old_name: &str,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut callers = BTreeSet::new();
    let mut re_exports = BTreeSet::new();
    let mut domain_words = Vec::new();
    for file in index.importers(def_abs) {
        let tree = &sources[file];
        if file == def_abs {
            continue;
        }
        let file_imports = imports::imported_with(file, tree, |p| sources.contains_key(p));
        let mut call_targets = BTreeSet::new();
        let mut direct = false;
        for imp in file_imports.iter().filter(|imp| imp.module == def_abs) {
            match imp.name.as_deref() {
                Some(name) if name == old_name => {
                    direct = true;
                    call_targets.insert(imp.bound.clone());
                }
                None => {
                    call_targets.insert(format!("{}.{old_name}", imp.bound));
                }
                _ => {}
            }
        }
        let calls_target = |n: Node<'_>| {
            n.kind() == "call"
                && n.field("function")
                    .is_some_and(|callee| call_targets.contains(callee.text().as_ref()))
        };
        if !direct && !tree.root().dfs().any(calls_target) {
            continue;
        }
        let rel = relative_display(root, file);
        let is_init = file.file_name().is_some_and(|n| n == "__init__.py");
        let explicit_reexport =
            static_dunder_all_names(tree).is_some_and(|all| all.contains(old_name));
        if is_init || explicit_reexport {
            re_exports.insert(rel.clone());
        } else {
            callers.insert(rel.clone());
        }
        for imp in &file_imports {
            if imp.module == def_abs
                && imp.name.as_deref() == Some(old_name)
                && imp.bound != old_name
            {
                extract_domain_tokens(&imp.bound, old_name, &mut domain_words);
            }
        }
        for node in tree.root().dfs() {
            if node.kind() == "function_definition"
                && node.dfs().any(calls_target)
                && let Some(name) = node.field("name")
            {
                extract_domain_tokens(&name.text(), old_name, &mut domain_words);
            }
        }
    }
    (
        callers.into_iter().collect(),
        re_exports.into_iter().collect(),
        domain_words,
    )
}

fn extract_domain_tokens(identifier: &str, verb: &str, out: &mut Vec<String>) {
    for part in identifier.split('_') {
        let lower = part.to_ascii_lowercase();
        if lower.len() >= 3
            && lower != verb
            && !VAGUE_DOMAIN_WORDS.contains(&lower.as_str())
            && !out.contains(&lower)
        {
            out.push(lower);
        }
    }
}

fn build_domain_suggestions(
    def_abs: &Path,
    def_tree: &Root,
    verb: &str,
    caller_words: &[String],
    defs_by_name: &BTreeMap<String, Vec<(PathBuf, usize)>>,
) -> Vec<String> {
    let mut candidates = Vec::new();
    if let Some(stem) = def_abs.file_stem().and_then(|s| s.to_str()) {
        let lower = stem.trim_start_matches('_').to_ascii_lowercase();
        if !lower.is_empty() && lower != verb && !VAGUE_DOMAIN_WORDS.contains(&lower.as_str()) {
            candidates.push(format!("{verb}_{lower}"));
        }
    }
    for word in caller_words {
        let cand = format!("{verb}_{word}");
        if !candidates.contains(&cand) {
            candidates.push(cand);
        }
    }
    candidates
        .into_iter()
        .filter(|cand| !defs_by_name.contains_key(cand) && !uses_identifier(def_tree, cand))
        .take(5)
        .collect()
}

/// A new global can capture an existing read (including a builtin) even without a binding.
fn uses_identifier(tree: &Root, name: &str) -> bool {
    tree.root()
        .dfs()
        .any(|n| n.kind() == "identifier" && n.text() == name && !label(&n))
}

/// Plans an atomic, collision-safe cross-file rename of a top-level symbol definition.
pub(crate) fn plan_workspace_rename_symbol(
    root: &Path,
    def_abs: &Path,
    def_node: &Node<'_>,
    new_name: &str,
) -> Result<Edits> {
    ensure!(
        crate::codemod::files::is_valid_python_identifier(new_name),
        "invalid Python identifier `{new_name}`"
    );
    ensure!(
        matches!(
            def_node.kind().as_ref(),
            "function_definition" | "class_definition"
        ) && top(def_node),
        "workspace rename requires an undecorated top-level function or class definition"
    );
    let def_name_node = def_node.field("name").context("missing definition name")?;
    let old_name = def_name_node.text().into_owned();
    ensure!(
        new_name != old_name,
        "new_name `{new_name}` must differ from `{old_name}`"
    );

    let ws_root =
        project_root(root, &[def_abs.to_path_buf()]).unwrap_or_else(|_| root.to_path_buf());
    let canon_ws = fs::canonicalize(&ws_root).unwrap_or_else(|_| ws_root.clone());
    let canon_def = fs::canonicalize(def_abs).unwrap_or_else(|_| def_abs.to_path_buf());

    let py_files = collect_python_files(&canon_ws)?;
    let sources: Sources = py_files
        .into_iter()
        .map(|file| {
            let text = fs::read_to_string(&file)
                .with_context(|| format!("cannot read {}", file.display()))?;
            Ok((file, syntax::parse(&text)))
        })
        .collect::<Result<Sources>>()?;

    let def_tree = sources
        .get(&canon_def)
        .with_context(|| format!("missing defining module {}", canon_def.display()))?;
    ensure!(
        !imports_hamilton(def_tree),
        "refusing to rename symbol in Hamilton module {}",
        canon_def.display()
    );
    ensure!(
        !reflective(def_tree),
        "refusing to rename `{old_name}` in module with dynamic/reflection calls"
    );

    check_external_entrypoints(&canon_ws, &canon_def, &sources, &old_name)?;

    if let Some((collision, _)) = sources
        .iter()
        .filter(|(path, _)| **path != canon_def && is_production_path(&canon_ws, path))
        .find(|(_, tree)| {
            public_top_level_definitions(tree)
                .into_iter()
                .any(|(name, _)| name == new_name)
        })
    {
        bail!(
            "`{new_name}` already collides with a public definition in {}",
            relative_display(&canon_ws, collision)
        );
    }
    ensure!(
        !uses_identifier(def_tree, new_name),
        "`{new_name}` is already bound in {}",
        relative_display(&canon_ws, &canon_def)
    );
    ensure!(
        count_top_level_bindings(def_tree, &old_name) == 1,
        "`{old_name}` is bound multiple times at module level in {}",
        relative_display(&canon_ws, &canon_def)
    );

    let def_mod_name = imports::module_name(&canon_def, |p| sources.contains_key(p));
    for (other_abs, other_tree) in &sources {
        if other_abs != &canon_def
            && has_qualified_string_ref(other_tree, def_mod_name.as_deref(), &old_name)
        {
            bail!(
                "refusing to rename `{old_name}`: qualified string reference found in {}",
                relative_display(&canon_ws, other_abs)
            );
        }
    }

    let mut edits: Edits = BTreeMap::new();
    let mut def_edits = vec![edit(&def_name_node, new_name)];
    update_dunder_all_and_check_strings(def_tree, &old_name, new_name, &mut def_edits)?;
    let scoped_def_edits =
        rewrite_scoped_references(def_tree, &old_name, new_name, &def_name_node.range())?;
    def_edits.extend(scoped_def_edits);
    edits.insert(canon_def.clone(), def_edits);

    rename_importers(&sources, canon_def, old_name, new_name, &mut edits)?;
    Ok(edits)
}

fn rename_importers(
    sources: &Sources,
    canon_def: PathBuf,
    old_name: String,
    new_name: &str,
    edits: &mut Edits,
) -> Result<()> {
    let index = WorkspaceIndex::build(sources);
    let mut queue: VecDeque<(PathBuf, String)> = VecDeque::from([(canon_def, old_name)]);
    let mut visited: BTreeSet<(PathBuf, String)> = BTreeSet::new();

    while let Some((target_mod, target_old)) = queue.pop_front() {
        if !visited.insert((target_mod.clone(), target_old.clone())) {
            continue;
        }
        for caller_path in index.importers(&target_mod) {
            let caller_tree = &sources[caller_path];
            if caller_path == &target_mod {
                continue;
            }
            let (caller_edits, reexported) = plan_caller_module_edits(
                sources,
                caller_path,
                caller_tree,
                &target_mod,
                &target_old,
                new_name,
            )?;
            if !caller_edits.is_empty() {
                edits
                    .entry(caller_path.clone())
                    .or_default()
                    .extend(caller_edits);
            }
            if reexported {
                queue.push_back((caller_path.clone(), target_old.clone()));
            }
        }
    }

    Ok(())
}

fn check_external_entrypoints(
    ws_root: &Path,
    def_abs: &Path,
    sources: &Sources,
    old_name: &str,
) -> Result<()> {
    let rel_paths: Vec<String> = sources
        .keys()
        .map(|p| relative_display(ws_root, p))
        .collect();
    let mut entry_points =
        EntryPoints::registered_for(rel_paths.iter().map(String::as_str), |rel| {
            fs::read_to_string(ws_root.join(rel)).ok()
        });
    let dotted = imports::module_name(def_abs, |p| sources.contains_key(p));
    for path in crate::source::files_under(ws_root, &[PathBuf::from(".")], names_code_from_outside)?
    {
        let disk = ws_root.join(path);
        if sources.contains_key(&disk) {
            continue;
        }
        let text = fs::read_to_string(&disk)
            .with_context(|| format!("cannot inspect {}", disk.display()))?;
        let extension = disk.extension().and_then(|e| e.to_str());
        let names_module = dotted.as_deref().is_some_and(|module| {
            let stem = module.rsplit('.').next().unwrap_or(module);
            text.contains(&format!("{stem}.{old_name}"))
                || text.contains(&format!("{stem}:{old_name}"))
                || text.contains(&format!("from {module} import"))
                || text.contains(&format!("import {module}"))
        });
        if names_module || matches!(extension, Some("ipynb" | "pyi" | "py")) {
            entry_points.name_outside(&text);
        }
    }
    if dotted
        .as_deref()
        .is_some_and(|m| entry_points.is_callable(m, old_name))
        || entry_points.is_named_outside(old_name)
    {
        bail!("refusing to rename registered entry-point or externally named symbol `{old_name}`");
    }
    Ok(())
}

fn has_qualified_string_ref(tree: &Root, mod_name: Option<&str>, symbol: &str) -> bool {
    let colon_ref = mod_name.map(|m| format!("{m}:{symbol}"));
    let dot_ref = mod_name.map(|m| format!("{m}.{symbol}"));
    tree.root().dfs().any(|node| {
        node.kind() == "string"
            && syntax::python_string_literal(&node).is_some_and(|val| {
                colon_ref.as_deref() == Some(val.as_str())
                    || dot_ref.as_deref() == Some(val.as_str())
            })
    })
}

fn count_top_level_bindings(tree: &Root, name: &str) -> usize {
    let mut count = 0usize;
    for stmt in tree.root().children() {
        match stmt.kind().as_ref() {
            "function_definition" | "class_definition" => {
                if stmt.field("name").is_some_and(|n| n.text() == name) {
                    count += 1;
                }
            }
            "decorated_definition" => {
                if stmt
                    .field("definition")
                    .and_then(|d| d.field("name"))
                    .is_some_and(|n| n.text() == name)
                {
                    count += 1;
                }
            }
            "expression_statement" => {
                if let Some(assign) = stmt
                    .named_children()
                    .next()
                    .filter(|n| n.kind() == "assignment")
                    && let Some(left) = assign.field("left")
                    && left
                        .dfs()
                        .any(|n| n.kind() == "identifier" && n.text() == name && is_bound(&n))
                {
                    count += 1;
                }
            }
            "import_statement" | "import_from_statement" => {
                for item in stmt.field_children("name") {
                    let bound = item.field("alias").unwrap_or(item);
                    if bound.text().split('.').next() == Some(name) {
                        count += 1;
                    }
                }
            }
            _ => {}
        }
    }
    count
}

fn update_dunder_all_and_check_strings(
    tree: &Root,
    old: &str,
    new: &str,
    edits: &mut Vec<ByteEdit>,
) -> Result<()> {
    let exports: BTreeSet<_> = if identifiers(tree, "__all__").next().is_some() {
        literal_exports(tree).context("cannot update dynamic `__all__`")?
    } else {
        Vec::new()
    }
    .into_iter()
    .map(|n| n.range().start)
    .collect();
    for node in tree.root().dfs() {
        if node.kind() != "string" {
            continue;
        }
        let Some(val) = syntax::python_string_literal(&node) else {
            continue;
        };
        if val != old {
            continue;
        }
        if exports.contains(&node.range().start) {
            edits.push(edit(&node, &node.text().replace(old, new)));
        } else {
            let in_doc = node
                .parent()
                .is_some_and(|p| crate::python_ast::is_docstring(&p));
            if !in_doc {
                bail!("string literal `{old}` outside static `__all__` blocks safe rename");
            }
        }
    }
    Ok(())
}

/// Rewrites every module-level and non-shadowed reference to `old` in `tree` to `new`, preserving
/// unrelated shadowed local bindings and rejecting capture collisions.
fn rewrite_scoped_references(
    tree: &Root,
    old: &str,
    new: &str,
    binding_range: &Range<usize>,
) -> Result<Vec<ByteEdit>> {
    if tree.root().dfs().any(|node| {
        node.kind() == "identifier"
            && node.text() == old
            && node.parent().is_some_and(|p| {
                matches!(p.kind().as_ref(), "global_statement" | "nonlocal_statement")
            })
    }) {
        bail!("`{old}` is declared global/nonlocal and cannot be renamed safely");
    }
    let mut edits = Vec::new();
    for ident in tree.root().dfs() {
        if ident.kind() != "identifier"
            || ident.text() != old
            || binding_range.contains(&ident.range().start)
            || label(&ident)
            || imported_name(&ident)
        {
            continue;
        }
        match resolve_scope_state(&ident, old, new) {
            ScopeState::Free => {
                ensure!(
                    !is_bound(&ident),
                    "`{old}` is rebound outside its declaration"
                );
                edits.push(edit(&ident, new));
            }
            ScopeState::Shadowed => {}
            ScopeState::AmbiguousClass => {
                bail!("class body may read `{old}` before binding it")
            }
            ScopeState::CaptureCollision => {
                bail!("renaming `{old}` to `{new}` would be captured by a local `{new}` binding");
            }
        }
    }
    Ok(edits)
}

enum ScopeState {
    AmbiguousClass,
    Free,
    Shadowed,
    CaptureCollision,
}

fn resolve_scope_state(ident: &Node<'_>, old: &str, new: &str) -> ScopeState {
    let mut enclosing_scopes = Vec::new();
    let mut current = ident.clone();
    while let Some(parent) = current.parent() {
        let kind = parent.kind();
        let enters_body = match kind.as_ref() {
            "function_definition" | "lambda" => {
                parent.field("body").is_some_and(|body| {
                    body.range().start <= ident.range().start
                        && ident.range().end <= body.range().end
                }) || parent.field("parameters").is_some_and(|params| {
                    params.range().start <= ident.range().start
                        && ident.range().end <= params.range().end
                        && is_parameter_name(ident)
                })
            }
            "class_definition" => parent.field("body").is_some_and(|body| {
                body.range().start <= ident.range().start && ident.range().end <= body.range().end
            }),
            "list_comprehension"
            | "set_comprehension"
            | "dictionary_comprehension"
            | "generator_expression" => !parent
                .named_children()
                .find(|c| c.kind() == "for_in_clause")
                .and_then(|clause| clause.field("right"))
                .is_some_and(|right| right.range().contains(&ident.range().start)),
            _ => false,
        };
        if enters_body {
            enclosing_scopes.push(parent.clone());
        }
        current = parent;
    }

    let mut captured_new = false;
    for (idx, scope) in enclosing_scopes.iter().enumerate() {
        if scope.kind() == "class_definition" {
            if idx == 0 {
                let binds_old_in_class = scope_directly_binds(scope, old);
                if binds_old_in_class {
                    return ScopeState::AmbiguousClass;
                }
                if scope_directly_binds(scope, new) {
                    captured_new = true;
                }
            }
            continue;
        }
        if scope_directly_binds(scope, old) {
            return ScopeState::Shadowed;
        }
        if scope_directly_binds(scope, new) {
            captured_new = true;
        }
    }
    if captured_new {
        ScopeState::CaptureCollision
    } else {
        ScopeState::Free
    }
}

fn scope_directly_binds(scope: &Node<'_>, name: &str) -> bool {
    let scope_id = scope.node_id();
    for node in scope.dfs() {
        if node.kind() != "identifier" || node.text() != name || label(&node) {
            continue;
        }
        if !is_bound(&node) && !is_parameter_name(&node) {
            continue;
        }
        let owner = node.ancestors().find(|ancestor| {
            ancestor.node_id() == scope_id
                || matches!(
                    ancestor.kind().as_ref(),
                    "function_definition"
                        | "class_definition"
                        | "lambda"
                        | "list_comprehension"
                        | "set_comprehension"
                        | "dictionary_comprehension"
                        | "generator_expression"
                )
        });
        if owner.is_some_and(|anc| anc.node_id() == scope_id) {
            if scope.kind() == "function_definition"
                && scope
                    .field("name")
                    .is_some_and(|n| n.range() == node.range())
            {
                continue;
            }
            if scope.kind() == "class_definition"
                && scope
                    .field("name")
                    .is_some_and(|n| n.range() == node.range())
            {
                continue;
            }
            return true;
        }
    }
    false
}

fn plan_caller_module_edits(
    sources: &Sources,
    caller_path: &Path,
    caller_tree: &Root,
    target_mod: &Path,
    target_old: &str,
    new_name: &str,
) -> Result<(Vec<ByteEdit>, bool)> {
    let mut edits = Vec::new();
    let mut reexported = false;
    let mut unaliased_import_range: Option<Range<usize>> = None;

    for stmt in caller_tree.root().dfs() {
        if stmt.kind() != "import_from_statement" {
            continue;
        }
        if imports::resolve_from_module(caller_path, &stmt, &|p| sources.contains_key(p)).as_deref()
            != Some(target_mod)
        {
            continue;
        }
        if stmt.children().any(|c| c.kind() == "wildcard_import") {
            bail!(
                "unresolved wildcard import from {} in {}",
                target_mod.display(),
                caller_path.display()
            );
        }
        for item in stmt.field_children("name") {
            let name_node = item.field("name").unwrap_or_else(|| item.clone());
            if name_node.text() != target_old {
                continue;
            }
            ensure!(
                top(&stmt),
                "non-top-level import of `{target_old}` in {}",
                caller_path.display()
            );
            ensure!(
                !reflective(caller_tree),
                "dynamic/reflection call in caller {}",
                caller_path.display()
            );

            edits.push(edit(&name_node, new_name));
            if item.field("alias").is_none() {
                unaliased_import_range = Some(item.range());
            }
        }
    }

    if let Some(import_range) = unaliased_import_range {
        ensure!(
            !uses_identifier(caller_tree, new_name),
            "`{new_name}` is already bound in caller {}",
            caller_path.display()
        );
        ensure!(
            count_top_level_bindings(caller_tree, target_old) == 1,
            "`{target_old}` is bound multiple times in caller {}",
            caller_path.display()
        );
        edits.extend(rewrite_scoped_references(
            caller_tree,
            target_old,
            new_name,
            &import_range,
        )?);
        update_dunder_all_and_check_strings(caller_tree, target_old, new_name, &mut edits)?;
        reexported = true;
    }

    rename_module_attributes(
        sources,
        caller_path,
        caller_tree,
        target_mod,
        target_old,
        new_name,
        &mut edits,
    )?;
    Ok((edits, reexported))
}

fn rename_module_attributes(
    sources: &Sources,
    caller_path: &Path,
    caller_tree: &Root,
    target_mod: &Path,
    target_old: &str,
    new_name: &str,
    edits: &mut Vec<ByteEdit>,
) -> Result<()> {
    let module_imports: Vec<imports::Import> =
        imports::imported_with(caller_path, caller_tree, |p| sources.contains_key(p))
            .into_iter()
            .filter(|imp| imp.module == target_mod && imp.name.is_none())
            .collect();
    for imp in module_imports {
        ensure!(
            imp.scope == ImportScope::TopLevel,
            "deferred module import in {}",
            caller_path.display()
        );
        ensure!(
            !reflective(caller_tree),
            "dynamic/reflection call in module-importing caller {}",
            caller_path.display()
        );
        let head = imp.bound.split('.').next().unwrap_or(imp.bound.as_str());
        ensure!(
            module_head_only_imported(caller_tree, head),
            "imported module name `{head}` is rebound in {}",
            caller_path.display()
        );
        ensure!(
            !module_binding_escapes(caller_tree, &imp.bound),
            "imported module `{}` escapes as a value in {}",
            imp.bound,
            caller_path.display()
        );
        if caller_tree.root().dfs().any(|n| {
            n.kind() == "string"
                && syntax::python_string_literal(&n).as_deref() == Some(target_old)
                && !n
                    .parent()
                    .is_some_and(|p| crate::python_ast::is_docstring(&p))
        }) {
            bail!(
                "string reference `{target_old}` in module-importing caller {}",
                caller_path.display()
            );
        }
        for attr in caller_tree.root().dfs() {
            if attr.kind() != "attribute" {
                continue;
            }
            let Some(obj) = attr.field("object") else {
                continue;
            };
            let Some(member) = attr.field("attribute") else {
                continue;
            };
            if obj.text() == imp.bound && member.text() == target_old {
                if attr.parent().is_some_and(|p| {
                    p.kind() == "delete_statement"
                        || p.field("left")
                            .is_some_and(|left| left.range() == attr.range())
                }) {
                    bail!(
                        "mutating `{}.{target_old}` in {}",
                        imp.bound,
                        caller_path.display()
                    );
                }
                edits.push(edit(&member, new_name));
            }
        }
    }

    Ok(())
}

fn module_head_only_imported(tree: &Root, head: &str) -> bool {
    let mut imported = false;
    for node in identifiers(tree, head) {
        if imported_name(&node) {
            let Some(stmt) = node.ancestors().find(|ancestor| {
                matches!(
                    ancestor.kind().as_ref(),
                    "import_statement" | "import_from_statement"
                )
            }) else {
                return false;
            };
            if !top(&stmt) {
                return false;
            }
            imported = true;
        } else if !label(&node) && (is_bound(&node) || is_parameter_name(&node)) {
            return false;
        }
    }
    imported
}

fn module_binding_escapes(tree: &Root, bound: &str) -> bool {
    if bound.contains('.') {
        for node in tree.root().dfs() {
            if node.kind() != "attribute" || node.text() != bound || imported_name(&node) {
                continue;
            }
            let is_attr_object = node.parent().is_some_and(|p| {
                p.kind() == "attribute"
                    && p.field("object")
                        .is_some_and(|obj| obj.range() == node.range())
            });
            if !is_attr_object {
                return true;
            }
        }
    } else {
        for node in tree.root().dfs() {
            if node.kind() != "identifier"
                || node.text() != bound
                || label(&node)
                || imported_name(&node)
            {
                continue;
            }
            let is_attr_object = node.parent().is_some_and(|p| {
                p.kind() == "attribute"
                    && p.field("object")
                        .is_some_and(|obj| obj.range() == node.range())
            });
            if !is_attr_object {
                return true;
            }
        }
    }
    false
}
