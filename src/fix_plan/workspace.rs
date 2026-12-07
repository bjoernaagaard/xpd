//! Cross-file workspace autofix runner coordinating Python import rewrites and untangle codemods.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use super::files::{
    ByteEdit, FileEdit, apply_byte_edits, collect_python_files, write_python_files,
};
use super::untangle_fixes::{UntangleMutation, plan_untangle_mutations};
use crate::fix_safety::Applicability;
use crate::imports;
use crate::names::{is_bound, is_parameter_name};
use crate::source::File;
use crate::syntax::{self, Node, Root};
use crate::workspace::Workspace;

type Sources = BTreeMap<PathBuf, Root>;
type Edits = BTreeMap<PathBuf, Vec<ByteEdit>>;

pub(crate) fn project_root(workspace_root: &Path, paths: &[PathBuf]) -> Result<PathBuf> {
    let mut roots = paths
        .iter()
        .map(|p| fs::canonicalize(workspace_root.join(p)))
        .collect::<std::io::Result<Vec<_>>>()?;
    let first = roots.pop().context("missing workspace path")?;
    let directory = if first.is_file() {
        first.parent().context("missing parent directory")?
    } else {
        &first
    };
    let common = directory
        .ancestors()
        .find(|p| roots.iter().all(|other| other.starts_with(p)))
        .context("paths must share a workspace")?;
    let root = if common.starts_with(workspace_root) {
        workspace_root
    } else {
        common
            .ancestors()
            .find(|p| !p.join("__init__.py").is_file())
            .unwrap_or(common)
    };
    ensure!(
        root.parent().is_some(),
        "workspace paths must share a project directory"
    );
    Ok(root.to_owned())
}

pub(crate) fn apply(
    workspace: &Workspace,
    paths: &[PathBuf],
    allowed: Applicability,
) -> Result<usize> {
    let selected = workspace.collect_files(paths)?;
    if selected.is_empty() {
        return Ok(0);
    }
    let root = project_root(&workspace.root, paths)?;
    let original = collect_python_files(&root)?
        .into_iter()
        .map(|p| {
            Ok((
                p.clone(),
                fs::read_to_string(&p).with_context(|| format!("cannot read {}", p.display()))?,
            ))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let mut sources: Sources = original
        .iter()
        .map(|(p, s)| (p.clone(), syntax::parse(s)))
        .collect();
    let selected_abs: BTreeSet<PathBuf> = selected
        .iter()
        .filter_map(|p| fs::canonicalize(workspace.root.join(p)).ok())
        .collect();
    let mut fixed = 0usize;
    let deleted = run_workspace_passes(
        workspace,
        &root,
        &selected,
        &selected_abs,
        allowed,
        &mut sources,
        &mut |_| {
            fixed += 1;
        },
    )?;
    write_workspace_changes(&root, &original, &sources, &deleted)?;
    Ok(fixed)
}

/// Outcome of in-memory workspace codemod verification (`xpd rules verify-fixes --unsafe-fixes`).
#[derive(Default)]
pub(crate) struct WorkspaceVerifyReport {
    pub(crate) by_rule: BTreeMap<String, usize>,
    pub(crate) parse_failures: Vec<(PathBuf, String)>,
    pub(crate) idempotence_failures: Vec<(PathBuf, String)>,
}

/// Verifies Python and `untangle/*` workspace codemods purely in memory on `root`.
pub(crate) fn verify_in_memory(
    workspace: &Workspace,
    root: &Path,
    selected: &[PathBuf],
) -> Result<WorkspaceVerifyReport> {
    let original = collect_python_files(root)?
        .into_iter()
        .map(|p| {
            Ok((
                p.clone(),
                fs::read_to_string(&p).with_context(|| format!("cannot read {}", p.display()))?,
            ))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let mut sources: Sources = original
        .iter()
        .map(|(p, s)| (p.clone(), syntax::parse(s)))
        .collect();
    let selected_abs: BTreeSet<PathBuf> = selected
        .iter()
        .filter_map(|p| fs::canonicalize(root.join(p)).ok())
        .collect();
    let mut report = WorkspaceVerifyReport::default();
    let _deleted = run_workspace_passes(
        workspace,
        root,
        selected,
        &selected_abs,
        Applicability::Unsafe,
        &mut sources,
        &mut |rule| {
            *report.by_rule.entry(rule.to_owned()).or_default() += 1;
        },
    )?;
    for (path, tree) in &sources {
        let Some(before) = original.get(path) else {
            continue;
        };
        if tree.source() != before && !crate::scan::accepts_rewrite(path, before, tree.source()) {
            let shown = path.strip_prefix(root).unwrap_or(path).to_path_buf();
            report.parse_failures.push((
                shown,
                "workspace codemod produced invalid syntax".to_owned(),
            ));
        }
    }
    let after_first: BTreeMap<PathBuf, String> = sources
        .iter()
        .map(|(p, t)| (p.clone(), t.source().to_owned()))
        .collect();
    let mut second_count = 0usize;
    let remaining_selected: Vec<PathBuf> = selected
        .iter()
        .filter(|p| fs::canonicalize(root.join(p)).is_ok_and(|abs| sources.contains_key(&abs)))
        .cloned()
        .collect();
    let remaining_abs: BTreeSet<PathBuf> = remaining_selected
        .iter()
        .filter_map(|p| fs::canonicalize(root.join(p)).ok())
        .collect();
    let mut second_rules: Vec<String> = Vec::new();
    let _ = run_workspace_passes(
        workspace,
        root,
        &remaining_selected,
        &remaining_abs,
        Applicability::Unsafe,
        &mut sources,
        &mut |rule| {
            second_count += 1;
            second_rules.push(rule.to_owned());
        },
    )?;
    if second_count > 0 {
        for (path, before) in &after_first {
            let changed = sources
                .get(path)
                .is_none_or(|after| after.source() != before);
            if changed {
                let shown = path.strip_prefix(root).unwrap_or(path).to_path_buf();
                report.idempotence_failures.push((
                    shown,
                    format!(
                        "second workspace pass applied {second_count} fixes ({})",
                        second_rules.join(", ")
                    ),
                ));
                break;
            }
        }
    }
    Ok(report)
}

fn run_workspace_passes(
    workspace: &Workspace,
    root: &Path,
    selected: &[PathBuf],
    selected_abs: &BTreeSet<PathBuf>,
    allowed: Applicability,
    sources: &mut Sources,
    record: &mut impl FnMut(&str),
) -> Result<BTreeSet<PathBuf>> {
    if allowed >= Applicability::Unsafe {
        let py_catalog = workspace.catalog.with_rules_filter(
            crate::fix_spec::PYTHON_WORKSPACE_FIX_RULES
                .into_iter()
                .map(|name| format!("python/{name}"))
                .collect(),
        );
        let cache = crate::scan::ScanCache::new(&py_catalog);
        let mut index = WorkspaceIndex::build(sources);
        for _ in 0..10 {
            let mut progressed = false;
            for path in selected {
                let Ok(disk) = fs::canonicalize(workspace.root.join(path))
                    .or_else(|_| fs::canonicalize(root.join(path)))
                else {
                    continue;
                };
                while let Some(tree) = sources.get(&disk) {
                    let found = cache.report(
                        File {
                            path,
                            disk: Some(&disk),
                        },
                        tree.source(),
                        &workspace.settings,
                    );
                    let Some((rule_id, edits)) = found
                        .found
                        .iter()
                        .filter(|f| f.id().package() == "python")
                        .find_map(|f| {
                            let matched = tree.root().dfs().find(|n| {
                                n.range() == f.range
                                    && matches!(
                                        n.kind().as_ref(),
                                        "aliased_import"
                                            | "assignment"
                                            | "type_alias_statement"
                                            | "function_definition"
                                            | "class_definition"
                                            | "import_from_statement"
                                    )
                            })?;
                            plan_with_index(
                                sources,
                                Some(&index),
                                &disk,
                                tree,
                                f.id().name(),
                                &matched,
                            )
                            .map(|e| (f.id().to_string(), e))
                        })
                    else {
                        break;
                    };
                    let mut touched = Vec::with_capacity(edits.len());
                    for (file, changes) in edits {
                        let before = sources.get_mut(&file).context("missing workspace source")?;
                        *before = syntax::parse(&apply_byte_edits(before.source(), changes));
                        touched.push(file);
                    }
                    for file in touched {
                        index.reindex_file(&file, sources);
                    }
                    record(&rule_id);
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }
    }
    let deleted = apply_untangle_workspace(workspace, root, selected_abs, allowed, sources, record);
    Ok(deleted)
}

fn apply_untangle_workspace(
    workspace: &Workspace,
    root: &Path,
    selected_abs: &BTreeSet<PathBuf>,
    allowed: Applicability,
    sources: &mut Sources,
    record: &mut impl FnMut(&str),
) -> BTreeSet<PathBuf> {
    let mut deleted: BTreeSet<PathBuf> = BTreeSet::new();
    for _ in 0..32 {
        let ws_files: Vec<PathBuf> = sources
            .keys()
            .map(|p| p.strip_prefix(root).unwrap_or(p).to_path_buf())
            .collect();
        let ws_sources: Vec<Option<String>> = sources
            .values()
            .map(|t| Some(t.source().to_owned()))
            .collect();
        let Ok(pass) =
            crate::workspace_rules::run_in_memory(root, &workspace.catalog, &ws_files, &ws_sources)
        else {
            break;
        };
        let planned = plan_untangle_mutations(root, sources, selected_abs, &pass.issues, allowed);
        if planned.is_empty() {
            break;
        }
        let mut progressed = false;
        for item in planned {
            let mut staged_edits: Vec<(PathBuf, syntax::Root)> = Vec::new();
            let mut staged_deletes: Vec<PathBuf> = Vec::new();
            let mut all_valid = true;
            for mutation in item.mutations {
                match mutation {
                    UntangleMutation::Edit { path, edits } => {
                        let Some(before) = sources.get(&path) else {
                            all_valid = false;
                            break;
                        };
                        let next = apply_byte_edits(before.source(), edits);
                        if next == before.source()
                            || !crate::scan::accepts_rewrite(&path, before.source(), &next)
                        {
                            all_valid = false;
                            break;
                        }
                        staged_edits.push((path, syntax::parse(&next)));
                    }
                    UntangleMutation::DeleteFile { path } => {
                        if !sources.contains_key(&path) {
                            all_valid = false;
                            break;
                        }
                        staged_deletes.push(path);
                    }
                }
            }
            if !all_valid || (staged_edits.is_empty() && staged_deletes.is_empty()) {
                continue;
            }
            for (path, parsed) in staged_edits {
                sources.insert(path, parsed);
            }
            for path in staged_deletes {
                sources.remove(&path);
                deleted.insert(path);
            }
            record(&item.rule);
            progressed = true;
        }
        if !progressed {
            break;
        }
    }
    deleted
}

fn write_workspace_changes(
    root: &Path,
    original: &BTreeMap<PathBuf, String>,
    sources: &Sources,
    deleted: &BTreeSet<PathBuf>,
) -> Result<()> {
    let mut changes: Vec<_> = sources
        .iter()
        .filter_map(|(path, after)| {
            let after = after.source();
            let before = original.get(path)?;
            (before != after).then_some(FileEdit {
                path,
                before: Some(before),
                after: Some(after),
            })
        })
        .collect();
    for path in deleted {
        if let Some(before) = original.get(path) {
            changes.push(FileEdit {
                path,
                before: Some(before),
                after: None,
            });
        }
    }
    if !changes.is_empty() {
        write_python_files(root, &changes)?;
    }
    Ok(())
}

fn edit(node: &Node<'_>, replacement: &str) -> ByteEdit {
    ByteEdit {
        start: node.range().start,
        end: node.range().end,
        replacement: replacement.to_owned(),
    }
}

fn top(node: &Node<'_>) -> bool {
    node.parent().is_some_and(|p| p.kind() == "module")
}

fn dynamic(tree: &Root) -> bool {
    tree.root().dfs().any(|n| {
        n.is_error()
            || n.is_missing()
            || n.kind() == "identifier"
                && matches!(
                    n.text().as_ref(),
                    "eval" | "exec" | "locals" | "globals" | "vars"
                )
    })
}

fn binds(n: &Node<'_>) -> bool {
    is_bound(n) || is_parameter_name(n)
}

fn identifiers<'a>(tree: &'a Root, name: &str) -> std::vec::IntoIter<Node<'a>> {
    tree.root()
        .dfs()
        .filter(|n| n.kind() == "identifier" && n.text() == name)
        .collect::<Vec<_>>()
        .into_iter()
}

fn label(n: &Node<'_>) -> bool {
    n.parent().is_some_and(|p| match p.kind().as_ref() {
        "attribute" => p.field("attribute").is_some_and(|a| a.range() == n.range()),
        "keyword_argument" => p.field("name").is_some_and(|a| a.range() == n.range()),
        _ => false,
    })
}

fn imported_name(n: &Node<'_>) -> bool {
    n.ancestors().take_while(|p| p.kind() != "block").any(|p| {
        matches!(
            p.kind().as_ref(),
            "import_statement" | "import_from_statement"
        )
    })
}

fn references(tree: &Root, old: &str, new: &str, except: &Range<usize>) -> Option<Vec<ByteEdit>> {
    let mut edits = Vec::new();
    for n in identifiers(tree, old).filter(|n| !except.contains(&n.range().start) && !label(n)) {
        if binds(&n) {
            return None;
        }
        if !imported_name(&n) {
            edits.push(edit(&n, new));
        }
    }
    Some(edits)
}

fn collides(tree: &Root, new: &str, except: &Range<usize>) -> bool {
    identifiers(tree, new).any(|n| {
        !except.contains(&n.range().start) && !label(&n) && (!imported_name(&n) || binds(&n))
    })
}

/// Whether the workspace codemod for `rule` can plausibly fix `n` based on single-file checks.
pub(crate) fn can_plan_locally(tree: &Root, rule: &str, n: &Node<'_>) -> bool {
    if dynamic(tree) {
        return false;
    }
    match (rule, n.kind().as_ref()) {
        ("wildcard-import", "import_from_statement") => {
            top(n)
                && tree
                    .root()
                    .dfs()
                    .filter(|child| child.kind() == "wildcard_import")
                    .count()
                    == 1
                && identifiers(tree, "__all__").next().is_none()
        }
        ("import-alias", "aliased_import") => {
            let Some(parent) = n.parent() else {
                return false;
            };
            if !top(&parent) {
                return false;
            }
            let (Some(old_node), Some(new_node)) = (n.field("alias"), n.field("name")) else {
                return false;
            };
            let old = old_node.text().into_owned();
            let new = new_node.text().into_owned();
            if new.contains('.')
                || new == old
                || collides(tree, &new, &n.range())
                || tree.root().dfs().any(|x| x.kind() == "wildcard_import")
            {
                return false;
            }
            let Some(mut edits) = references(tree, &old, &new, &n.range()) else {
                return false;
            };
            export_strings(tree, &old, &new, &mut edits).is_some()
        }
        ("symbol-alias", "assignment" | "type_alias_statement" | "class_definition")
        | ("module-private-name", "assignment" | "function_definition" | "class_definition")
        | ("pass-through-function", "function_definition") => {
            rename_definition_local(tree, rule, n).is_some()
        }
        _ => false,
    }
}

struct WorkspaceIndex {
    importers_of: BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    attr_files: BTreeMap<String, BTreeSet<PathBuf>>,
    string_refs: BTreeMap<String, BTreeSet<PathBuf>>,
    file_imports: BTreeMap<PathBuf, Vec<PathBuf>>,
    file_attrs: BTreeMap<PathBuf, Vec<String>>,
    file_string_refs: BTreeMap<PathBuf, Vec<String>>,
}

impl WorkspaceIndex {
    fn build(sources: &Sources) -> Self {
        let mut idx = Self {
            importers_of: BTreeMap::new(),
            attr_files: BTreeMap::new(),
            string_refs: BTreeMap::new(),
            file_imports: BTreeMap::new(),
            file_attrs: BTreeMap::new(),
            file_string_refs: BTreeMap::new(),
        };
        for file in sources.keys() {
            idx.reindex_file(file, sources);
        }
        idx
    }

    fn reindex_file(&mut self, file: &Path, sources: &Sources) {
        if let Some(prev_targets) = self.file_imports.remove(file) {
            for target in prev_targets {
                if let Some(set) = self.importers_of.get_mut(&target) {
                    set.remove(file);
                }
            }
        }
        if let Some(prev_attrs) = self.file_attrs.remove(file) {
            for attr in prev_attrs {
                if let Some(set) = self.attr_files.get_mut(&attr) {
                    set.remove(file);
                }
            }
        }
        if let Some(prev_strs) = self.file_string_refs.remove(file) {
            for s in prev_strs {
                if let Some(set) = self.string_refs.get_mut(&s) {
                    set.remove(file);
                }
            }
        }
        let Some(tree) = sources.get(file) else {
            return;
        };
        let mut targets = BTreeSet::new();
        let mut attrs = BTreeSet::new();
        let mut str_refs = BTreeSet::new();
        for imported in imports::imported_with(file, tree, |p| sources.contains_key(p)) {
            targets.insert(imported.module);
        }
        for node in tree.root().dfs() {
            match node.kind().as_ref() {
                "import_from_statement" => {
                    if let Some(target) =
                        imports::resolve_from_module(file, &node, &|p| sources.contains_key(p))
                    {
                        targets.insert(target);
                    }
                }
                "attribute" => {
                    if let Some(attr) = node.field("attribute")
                        && attr.kind() == "identifier"
                    {
                        attrs.insert(attr.text().into_owned());
                    }
                }
                "string" => {
                    if let Some(val) = syntax::string_literal(&node) {
                        let leaf = val.rsplit(['.', ':']).next().unwrap_or(val.as_str());
                        if !leaf.is_empty()
                            && leaf.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                        {
                            str_refs.insert(leaf.to_owned());
                        }
                    }
                }
                _ => {}
            }
        }
        for target in &targets {
            self.importers_of
                .entry(target.clone())
                .or_default()
                .insert(file.to_path_buf());
        }
        for attr in &attrs {
            self.attr_files
                .entry(attr.clone())
                .or_default()
                .insert(file.to_path_buf());
        }
        for s in &str_refs {
            self.string_refs
                .entry(s.clone())
                .or_default()
                .insert(file.to_path_buf());
        }
        self.file_imports
            .insert(file.to_path_buf(), targets.into_iter().collect());
        self.file_attrs
            .insert(file.to_path_buf(), attrs.into_iter().collect());
        self.file_string_refs
            .insert(file.to_path_buf(), str_refs.into_iter().collect());
    }

    fn candidate_callers(&self, module: &Path, old: &str) -> BTreeSet<PathBuf> {
        let mut out = self.importers_of.get(module).cloned().unwrap_or_default();
        if let Some(files) = self.attr_files.get(old) {
            out.extend(files.iter().cloned());
        }
        out
    }

    fn has_external_string_ref(&self, module: &Path, old: &str) -> bool {
        self.string_refs
            .get(old)
            .is_some_and(|files| files.iter().any(|f| f != module))
    }
}

fn find_node_at(node: Node<'_>, line: usize, col: usize) -> Option<Node<'_>> {
    let start = node.start_pos();
    let end = node.end_pos();
    if line < start.line() + 1 || line > end.line() + 1 {
        return None;
    }
    if start.line() + 1 == line
        && start.column(&node) + 1 == col
        && matches!(
            node.kind().as_ref(),
            "aliased_import"
                | "assignment"
                | "type_alias_statement"
                | "function_definition"
                | "class_definition"
                | "import_from_statement"
        )
    {
        return Some(node);
    }
    for child in node.children() {
        if let Some(found) = find_node_at(child, line, col) {
            return Some(found);
        }
    }
    None
}

/// Demotes workspace Python issues whose cross-file planner declines to `fix: None` + `RefactorBrief`.
pub(crate) fn reconcile_workspace_fixes(
    root: &Path,
    files: &[PathBuf],
    sources: &[Option<String>],
    issues: &mut [crate::report::Issue],
) {
    let has_candidates = issues.iter().any(|issue| {
        issue.fix == Some(Applicability::Unsafe)
            && crate::fix_spec::is_python_workspace_fix_rule(issue.id.package(), issue.id.name())
    });
    if !has_candidates {
        return;
    }
    let parsed_sources: Sources = files
        .iter()
        .zip(sources.iter())
        .filter_map(|(path, src)| {
            let text = src.as_deref()?;
            if path.extension().and_then(|e| e.to_str()) != Some("py") {
                return None;
            }
            let abs = fs::canonicalize(root.join(path)).unwrap_or_else(|_| root.join(path));
            Some((abs, syntax::parse(text)))
        })
        .collect();
    let index = WorkspaceIndex::build(&parsed_sources);
    for issue in issues.iter_mut() {
        if issue.fix != Some(Applicability::Unsafe)
            || !crate::fix_spec::is_python_workspace_fix_rule(issue.id.package(), issue.id.name())
        {
            continue;
        }
        let abs =
            fs::canonicalize(root.join(&issue.file)).unwrap_or_else(|_| root.join(&issue.file));
        let feasible = issue
            .position
            .and_then(|pos| {
                let tree = parsed_sources.get(&abs)?;
                let matched = find_node_at(tree.root(), pos.line, pos.column)?;
                plan_with_index(
                    &parsed_sources,
                    Some(&index),
                    &abs,
                    tree,
                    issue.id.name(),
                    &matched,
                )
            })
            .is_some();
        if !feasible {
            issue.fix = None;
            if issue.fix_plan.is_none() {
                issue.fix_plan = Some(crate::fix_spec::FixPlanKind::RefactorBrief);
            }
        }
    }
}

fn plan_with_index(
    sources: &Sources,
    index: Option<&WorkspaceIndex>,
    path: &Path,
    tree: &Root,
    rule: &str,
    n: &Node<'_>,
) -> Option<Edits> {
    if dynamic(tree) {
        return None;
    }
    match (rule, n.kind().as_ref()) {
        ("wildcard-import", "import_from_statement") => {
            let edits = wildcard(sources, index, path, tree, n)?;
            Some(BTreeMap::from([(path.to_owned(), edits)]))
        }
        ("import-alias", "aliased_import") => {
            if !top(&n.parent()?) {
                return None;
            }
            let old = n.field("alias")?.text().into_owned();
            let new = n.field("name")?.text().into_owned();
            if new.contains('.')
                || new == old
                || collides(tree, &new, &n.range())
                || tree.root().dfs().any(|x| x.kind() == "wildcard_import")
            {
                return None;
            }
            let mut edits = references(tree, &old, &new, &n.range())?;
            edits.push(edit(n, &new));
            export_strings(tree, &old, &new, &mut edits)?;
            if imported_elsewhere(sources, index, path, &old)
                || string_referenced_elsewhere(sources, index, path, &old)
            {
                return None;
            }
            Some(BTreeMap::from([(path.to_owned(), edits)]))
        }
        ("symbol-alias", "assignment" | "type_alias_statement" | "class_definition")
        | ("module-private-name", "assignment" | "function_definition" | "class_definition")
        | ("pass-through-function", "function_definition") => {
            rename_definition(sources, index, path, tree, rule, n)
        }
        _ => None,
    }
}

fn rename_definition_local(
    tree: &Root,
    rule: &str,
    n: &Node<'_>,
) -> Option<(String, String, Vec<ByteEdit>)> {
    if tree
        .root()
        .dfs()
        .any(|node| node.kind() == "wildcard_import")
    {
        return None;
    }
    if rule == "module-private-name"
        && n.parent()
            .is_some_and(|p| p.kind() == "decorated_definition")
    {
        return None;
    }
    let owner = statement(n)?;
    let name = n.field("left").or_else(|| n.field("name"))?;
    let old = name.text().into_owned();
    let new = match rule {
        "symbol-alias" => symbol_alias_target(n)?,
        "pass-through-function" => forwarding(n)?,
        _ => old.strip_prefix('_')?.to_owned(),
    };
    let private = rule == "module-private-name";
    if new == old
        || new.is_empty()
        || private
            && (new.starts_with('_')
                || libcst_native::parse_module(&format!("{new} = None\n"), None).is_err())
    {
        return None;
    }
    if private {
        if collides(tree, &new, &name.range()) {
            return None;
        }
    } else if !stable_target(
        tree,
        &new,
        (rule == "symbol-alias").then(|| owner.range().start),
    ) {
        return None;
    }
    let except = if private { name.range() } else { owner.range() };
    let mut edits = references(tree, &old, &new, &except)?;
    if private {
        edits.push(edit(&name, &new));
        if identifiers(tree, "__all__").next().is_none() {
            let exports = implicit_exports(tree)?;
            let names = exports
                .iter()
                .map(|s| format!("\"{s}\""))
                .collect::<Vec<_>>()
                .join(", ");
            let end = tree.source().len();
            edits.push(ByteEdit {
                start: end,
                end,
                replacement: format!("\n__all__ = [{names}]\n"),
            });
        }
    } else {
        let rest = &tree.source()[owner.range().end..];
        let trailing = rest.split('\n').next().unwrap_or("");
        let trimmed = trailing.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            return None;
        }
        let mut end = owner.range().end + trailing.len();
        if tree.source().as_bytes().get(end) == Some(&b'\n') {
            end += 1;
        }
        edits.push(ByteEdit {
            start: owner.range().start,
            end,
            replacement: String::new(),
        });
    }
    export_strings(tree, &old, &new, &mut edits)?;
    Some((old, new, edits))
}

fn rename_definition(
    sources: &Sources,
    index: Option<&WorkspaceIndex>,
    path: &Path,
    tree: &Root,
    rule: &str,
    n: &Node<'_>,
) -> Option<Edits> {
    let (old, new, edits) = rename_definition_local(tree, rule, n)?;
    if string_referenced_elsewhere(sources, index, path, &old) {
        return None;
    }
    let mut changes = BTreeMap::from([(path.to_owned(), edits)]);
    if let Some(idx) = index {
        for file in idx.candidate_callers(path, &old) {
            let Some(caller) = sources.get(&file) else {
                continue;
            };
            let edits = caller_edits(sources, Some(idx), &file, caller, path, &old, &new)?;
            if !edits.is_empty() {
                changes.entry(file).or_default().extend(edits);
            }
        }
    } else {
        for (file, caller) in sources {
            let edits = caller_edits(sources, None, file, caller, path, &old, &new)?;
            if !edits.is_empty() {
                changes.entry(file.clone()).or_default().extend(edits);
            }
        }
    }
    Some(changes)
}

fn symbol_alias_target(n: &Node<'_>) -> Option<String> {
    match n.kind().as_ref() {
        "assignment" => n
            .field("right")
            .filter(|r| r.kind() == "identifier")
            .map(|r| r.text().into_owned()),
        "type_alias_statement" => n
            .named_children()
            .nth(1)
            .filter(|r| r.kind() == "identifier")
            .map(|r| r.text().into_owned()),
        "class_definition" => {
            let bases: Vec<Node<'_>> = n
                .field("superclasses")?
                .named_children()
                .filter(|c| c.kind() != "comment")
                .collect();
            if bases.len() != 1 || bases[0].kind() != "identifier" {
                return None;
            }
            let body = n.field("body")?;
            let stmts: Vec<Node<'_>> = body
                .named_children()
                .filter(|c| c.kind() != "comment")
                .collect();
            let empty_body = stmts.len() == 1
                && (stmts[0].kind() == "pass_statement"
                    || stmts[0].kind() == "expression_statement" && stmts[0].text() == "...");
            empty_body.then(|| bases[0].text().into_owned())
        }
        _ => None,
    }
}

fn statement<'a>(n: &Node<'a>) -> Option<Node<'a>> {
    let p = n.parent()?;
    let stmt = if matches!(
        p.kind().as_ref(),
        "expression_statement" | "decorated_definition"
    ) {
        p
    } else {
        n.clone()
    };
    top(&stmt).then_some(stmt)
}

fn forwarding(n: &Node<'_>) -> Option<String> {
    if n.children().any(|c| c.kind() == "async") {
        return None;
    }
    let body = n.field("body")?;
    let mut stmts = body.named_children();
    let ret = stmts.next()?;
    if ret.kind() != "return_statement" || stmts.next().is_some() {
        return None;
    }
    let call = ret.named_children().next()?;
    let target = call
        .field("function")
        .filter(|f| f.kind() == "identifier")?;
    let params = forwarded_parameters(n)?;
    let args = call.field("arguments")?;
    if !params.iter().map(String::as_str).eq(args
        .named_children()
        .map(|arg| &n.root().source()[arg.range()]))
        || params
            .iter()
            .any(|p| p.trim_start_matches('*') == target.text())
    {
        return None;
    }
    let target_name = target.text();
    let target_def = n.root().root().named_children().find(|stmt| {
        stmt.kind() == "function_definition"
            && stmt
                .field("name")
                .is_some_and(|id| id.text() == target_name)
    });
    if let Some(def) = target_def
        && forwarded_parameters(&def)? != params
    {
        return None;
    }
    Some(target_name.into_owned())
}

fn forwarded_parameters(function: &Node<'_>) -> Option<Vec<String>> {
    function
        .field("parameters")?
        .named_children()
        .map(|p| {
            let parameter = if p.kind() == "typed_parameter" {
                p.named_children().next()?
            } else {
                p
            };
            matches!(
                parameter.kind().as_ref(),
                "identifier" | "list_splat_pattern" | "dictionary_splat_pattern"
            )
            .then(|| parameter.text().into_owned())
        })
        .collect()
}

fn stable_target(tree: &Root, new: &str, before: Option<usize>) -> bool {
    let mut bindings = identifiers(tree, new).filter(binds);
    let Some(binding) = bindings.next() else {
        return false;
    };
    if bindings.next().is_some() || before.is_some_and(|end| binding.range().start >= end) {
        return false;
    }
    if is_parameter_name(&binding) {
        return false;
    }
    binding
        .ancestors()
        .take_while(|p| p.kind() != "block")
        .any(|p| {
            top(&p)
                && matches!(
                    p.kind().as_ref(),
                    "expression_statement"
                        | "function_definition"
                        | "class_definition"
                        | "decorated_definition"
                        | "import_statement"
                        | "import_from_statement"
                )
        })
}

fn literal_exports(tree: &Root) -> Option<Vec<Node<'_>>> {
    let mut uses = identifiers(tree, "__all__");
    let left = uses.next()?;
    let assignment = left.parent()?;
    if uses.next().is_some()
        || assignment.kind() != "assignment"
        || statement(&assignment).is_none()
        || assignment.field("left")?.range() != left.range()
    {
        return None;
    }
    let value = assignment.field("right")?;
    if !matches!(value.kind().as_ref(), "list" | "tuple") {
        return None;
    }
    let items = value.named_children().collect::<Vec<_>>();
    items
        .iter()
        .all(|n| syntax::string_literal(n).is_some())
        .then_some(items)
}

fn export_strings(tree: &Root, old: &str, new: &str, edits: &mut Vec<ByteEdit>) -> Option<()> {
    let exports = if identifiers(tree, "__all__").next().is_some() {
        literal_exports(tree)?
    } else {
        Vec::new()
    };
    for n in tree.root().dfs().filter(|n| {
        n.kind() == "string"
            && n.text()
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|word| word == old)
    }) {
        if !exports.iter().any(|e| e.range() == n.range())
            || syntax::string_literal(&n)?.as_str() != old
        {
            return None;
        }
        edits.push(edit(&n, &n.text().replace(old, new)));
    }
    Some(())
}

fn implicit_exports(tree: &Root) -> Option<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for stmt in tree.root().named_children() {
        let n = if stmt.kind() == "decorated_definition" {
            stmt.field("definition")?
        } else {
            stmt
        };
        let name = match n.kind().as_ref() {
            "function_definition" | "class_definition" => n.field("name")?,
            "comment" | "pass_statement" => continue,
            "expression_statement" => {
                let value = n.named_children().next()?;
                if value.kind() == "string" {
                    continue;
                }
                let left = value.field("left")?;
                if value.kind() != "assignment"
                    || left.kind() != "identifier"
                    || value.field("right")?.kind() == "assignment"
                {
                    return None;
                }
                left
            }
            "import_statement" | "import_from_statement" => {
                if n.children().any(|c| c.kind() == "wildcard_import") {
                    return None;
                }
                if n.field("module_name")
                    .is_some_and(|m| m.text() == "__future__")
                {
                    continue;
                }
                for item in n.field_children("name") {
                    let bound = item.field("alias").unwrap_or(item);
                    let text = bound.text();
                    let first = text.split('.').next()?;
                    if !first.starts_with('_') {
                        names.insert(first.to_owned());
                    }
                }
                continue;
            }
            _ => return None,
        };
        if !name.text().starts_with('_') {
            names.insert(name.text().into_owned());
        }
    }
    Some(names)
}

fn wildcard(
    sources: &Sources,
    index: Option<&WorkspaceIndex>,
    path: &Path,
    tree: &Root,
    n: &Node<'_>,
) -> Option<Vec<ByteEdit>> {
    if !top(n)
        || tree
            .root()
            .dfs()
            .filter(|child| child.kind() == "wildcard_import")
            .count()
            != 1
        || identifiers(tree, "__all__").next().is_some()
    {
        return None;
    }
    let star = n.children().find(|c| c.kind() == "wildcard_import")?;
    let module = imports::resolve_from_module(path, n, &|p| sources.contains_key(p))?;
    let defs = sources.get(&module)?;
    if dynamic(defs) {
        return None;
    }
    let exports = if identifiers(defs, "__all__").next().is_some() {
        literal_exports(defs)?
            .iter()
            .map(syntax::string_literal)
            .collect::<Option<BTreeSet<_>>>()?
    } else {
        implicit_exports(defs)?
    };
    let mut used = Vec::new();
    for name in exports {
        let mut read = false;
        for id in identifiers(tree, &name).filter(|id| !label(id)) {
            if binds(&id) {
                return None;
            }
            read |= !imported_name(&id);
        }
        if read {
            used.push(name);
        } else if imported_elsewhere(sources, index, path, &name) {
            return None;
        }
    }
    (!used.is_empty()).then(|| vec![edit(&star, &used.join(", "))])
}

fn module_leaf(module: &Path) -> Option<&str> {
    module.file_stem().and_then(|s| s.to_str()).map(|stem| {
        if stem == "__init__" {
            module
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or(stem)
        } else {
            stem
        }
    })
}

fn string_referenced_elsewhere(
    sources: &Sources,
    index: Option<&WorkspaceIndex>,
    path: &Path,
    old: &str,
) -> bool {
    if let Some(idx) = index {
        return idx.has_external_string_ref(path, old);
    }
    sources.iter().any(|(file, caller)| {
        file != path
            && caller.source().contains(old)
            && caller.root().dfs().any(|node| {
                node.kind() == "string"
                    && syntax::string_literal(&node).is_some_and(|val| {
                        val.rsplit(['.', ':']).next().unwrap_or(val.as_str()) == old
                    })
            })
    })
}

fn imported_elsewhere(
    sources: &Sources,
    index: Option<&WorkspaceIndex>,
    module: &Path,
    name: &str,
) -> bool {
    let checks_file = |path: &Path, tree: &Root| {
        imports::imported_with(path, tree, |p| sources.contains_key(p))
            .iter()
            .any(|i| {
                i.module == module
                    && (i.name.as_deref() == Some(name)
                        || i.name.is_none() && identifiers(tree, name).any(|n| label(&n)))
            })
            || tree
                .root()
                .dfs()
                .filter(|n| {
                    n.kind() == "import_from_statement"
                        && n.children().any(|c| c.kind() == "wildcard_import")
                })
                .any(|n| {
                    imports::resolve_from_module(path, &n, &|p| sources.contains_key(p)).as_deref()
                        == Some(module)
                })
    };
    if let Some(idx) = index {
        return idx
            .importers_of
            .get(module)
            .into_iter()
            .flatten()
            .filter(|p| p.as_path() != module)
            .any(|path| {
                sources
                    .get(path)
                    .is_some_and(|tree| checks_file(path, tree))
            });
    }
    let mod_leaf = module_leaf(module);
    sources
        .iter()
        .filter(|(p, _)| p.as_path() != module)
        .filter(|(_, tree)| {
            let src = tree.source();
            src.contains(name)
                || src.contains("import *")
                || mod_leaf.is_some_and(|leaf| src.contains(leaf))
        })
        .any(|(path, tree)| checks_file(path, tree))
}

struct RenameTarget<'a> {
    module: &'a Path,
    old: &'a str,
    new: &'a str,
}

fn caller_from_import_edits(
    sources: &Sources,
    index: Option<&WorkspaceIndex>,
    file: &Path,
    tree: &Root,
    target: &RenameTarget<'_>,
    edits: &mut Vec<ByteEdit>,
) -> Option<()> {
    let has_old = tree.source().contains(target.old);
    for stmt in tree
        .root()
        .dfs()
        .filter(|n| n.kind() == "import_from_statement")
    {
        if imports::resolve_from_module(file, &stmt, &|p| sources.contains_key(p)).as_deref()
            != Some(target.module)
        {
            continue;
        }
        if stmt.children().any(|c| c.kind() == "wildcard_import") {
            return None;
        }
        if !has_old {
            continue;
        }
        for item in stmt.field_children("name") {
            let name = item.field("name").unwrap_or_else(|| item.clone());
            if name.text() != target.old {
                continue;
            }
            if !top(&stmt) || dynamic(tree) {
                return None;
            }
            if item.field("alias").is_none() {
                if collides(tree, target.new, &item.range())
                    || imported_elsewhere(sources, index, file, target.old)
                    || tree.root().dfs().any(|n| n.kind() == "wildcard_import")
                {
                    return None;
                }
                edits.extend(references(tree, target.old, target.new, &item.range())?);
                export_strings(tree, target.old, target.new, edits)?;
            }
            edits.push(edit(&name, target.new));
        }
    }
    Some(())
}

fn caller_edits(
    sources: &Sources,
    index: Option<&WorkspaceIndex>,
    file: &Path,
    tree: &Root,
    module: &Path,
    old: &str,
    new: &str,
) -> Option<Vec<ByteEdit>> {
    let src = tree.source();
    let has_old = src.contains(old);
    let has_star = src.contains("import *");
    let has_dynamic_word = src.contains("eval")
        || src.contains("exec")
        || src.contains("locals")
        || src.contains("globals")
        || src.contains("vars");
    if !has_old && !has_star && !has_dynamic_word {
        return Some(Vec::new());
    }
    let mut edits = Vec::new();
    let target = RenameTarget { module, old, new };
    if has_old || has_star {
        caller_from_import_edits(sources, index, file, tree, &target, &mut edits)?;
    }
    let mut resolved_members = BTreeSet::new();
    if (has_old || has_dynamic_word) && module_leaf(module).is_none_or(|leaf| src.contains(leaf)) {
        for i in imports::imported_with(file, tree, |p| sources.contains_key(p))
            .iter()
            .filter(|i| i.module == module && i.name.is_none())
        {
            if dynamic(tree)
                || (has_old
                    && tree
                        .root()
                        .dfs()
                        .any(|n| syntax::string_literal(&n).as_deref() == Some(old)))
            {
                return None;
            }
            if !has_old {
                continue;
            }
            let head = i.bound.split('.').next()?;
            if identifiers(tree, head)
                .any(|n| binds(&n) && (!imported_name(&n) || n.start_pos().line() + 1 != i.line))
            {
                return None;
            }
            for n in identifiers(tree, old).filter(|n| {
                n.parent().is_some_and(|p| {
                    p.kind() == "attribute"
                        && p.field("object").is_some_and(|obj| obj.text() == i.bound)
                }) && label(n)
            }) {
                if i.scope != imports::ImportScope::TopLevel {
                    return None;
                }
                let attr = n.parent()?;
                if attr.parent().is_some_and(|p| {
                    p.kind() == "delete_statement"
                        || p.field("left")
                            .is_some_and(|left| left.range() == attr.range())
                }) {
                    return None;
                }
                resolved_members.insert(n.range().start);
                edits.push(edit(&n, new));
            }
        }
    }
    if has_old
        && identifiers(tree, old).any(|n| {
            n.parent().is_some_and(|p| p.kind() == "attribute")
                && label(&n)
                && !resolved_members.contains(&n.range().start)
        })
    {
        return None;
    }
    Some(edits)
}
