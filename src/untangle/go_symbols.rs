//! Per-file Go symbol, pass-through, and package-scoped reachability analysis.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use crate::ledger::FindingPlace;
use crate::native_code;
use crate::syntax::{Node, Root};

use super::{Finding, UntangleKind};

/// Whether a Go file is production code or a `*_test.go` file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GoFileRole {
    Production,
    Test,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PassThroughCheck {
    Disabled,
    Enabled,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PackageExportScope {
    PublicLibrary,
    Internal,
    Main,
}

/// A top-level Go function or type declaration.
#[derive(Debug)]
pub(super) struct GoDefinition {
    pub(super) name: String,
    pub(super) line: usize,
    pub(super) is_exported: bool,
    pub(super) is_type: bool,
    pub(super) has_directive: bool,
    pub(super) references: HashSet<String>,
}

/// A Go function or method whose body only forwards its parameters to one call.
#[derive(Debug)]
pub(super) struct GoPassThrough {
    pub(super) line: usize,
    pub(super) name: String,
    pub(super) callee: String,
    pub(super) callee_is_selector: bool,
    pub(super) is_method: bool,
    pub(super) is_exported: bool,
    pub(super) return_type_text: Option<String>,
}

/// Per-file syntax facts extracted from one Go source file.
#[derive(Debug)]
pub(super) struct GoFileFacts {
    pub(super) package_name: String,
    pub(super) generated_or_vendor: bool,
    pub(super) build_ignored: bool,
    pub(super) has_init: bool,
    pub(super) definitions: Vec<GoDefinition>,
    pub(super) type_names: HashSet<String>,
    pub(super) method_refs: HashMap<String, HashSet<String>>,
    pub(super) top_level_mentions: HashSet<String>,
    pub(super) directive_roots: HashSet<String>,
    pub(super) mentions: HashMap<String, usize>,
    pub(super) quoted: HashSet<String>,
    pub(super) pass_throughs: Vec<GoPassThrough>,
}

/// Go predeclared types and builtin functions that must not be flagged as pass-through calls.
const GO_PREDECLARED: &[&str] = &[
    "any",
    "append",
    "bool",
    "byte",
    "cap",
    "clear",
    "close",
    "comparable",
    "complex",
    "complex64",
    "complex128",
    "copy",
    "delete",
    "error",
    "float32",
    "float64",
    "imag",
    "int",
    "int8",
    "int16",
    "int32",
    "int64",
    "len",
    "make",
    "max",
    "min",
    "new",
    "panic",
    "print",
    "println",
    "real",
    "recover",
    "rune",
    "string",
    "uint",
    "uint8",
    "uint16",
    "uint32",
    "uint64",
    "uintptr",
];

/// Standard Go interface method names that may intentionally adapt a receiver method.
const GO_STD_INTERFACE_METHODS: &[&str] = &[
    "As",
    "Close",
    "Error",
    "Flush",
    "Format",
    "GoString",
    "Is",
    "Len",
    "Less",
    "MarshalBinary",
    "MarshalJSON",
    "MarshalText",
    "Read",
    "Scan",
    "Seek",
    "ServeHTTP",
    "String",
    "Swap",
    "Temporary",
    "Timeout",
    "UnmarshalBinary",
    "UnmarshalJSON",
    "UnmarshalText",
    "Unwrap",
    "Value",
    "Write",
];

/// Extracts package name, definitions, mentions, directives, and pass-throughs from one Go file.
pub(super) fn extract_facts(path: &Path, text: &str, role: GoFileRole, root: &Root) -> GoFileFacts {
    let source = root.root();
    let package_name = source
        .named_children()
        .find(|node| node.kind() == "package_clause")
        .and_then(|clause| {
            clause
                .named_children()
                .find(|child| child.kind() == "package_identifier")
        })
        .map_or_else(String::new, |id| id.text().into_owned());
    let generated_or_vendor = is_generated_or_vendor(path, text);
    let build_ignored = is_build_ignored(text);
    let pass_through_check =
        if role == GoFileRole::Production && !generated_or_vendor && !build_ignored {
            PassThroughCheck::Enabled
        } else {
            PassThroughCheck::Disabled
        };

    let mut facts = GoFileFacts {
        package_name,
        generated_or_vendor,
        build_ignored,
        has_init: false,
        definitions: Vec::new(),
        type_names: HashSet::new(),
        method_refs: HashMap::new(),
        top_level_mentions: HashSet::new(),
        directive_roots: HashSet::new(),
        mentions: HashMap::new(),
        quoted: HashSet::new(),
        pass_throughs: Vec::new(),
    };
    collect_top_level_items(&source, pass_through_check, &mut facts);
    collect_mentions_and_quoted(&source, &mut facts.mentions, &mut facts.quoted);
    facts
}

fn collect_top_level_items(
    source: &Node<'_>,
    pass_through_check: PassThroughCheck,
    facts: &mut GoFileFacts,
) {
    let import_aliases = go_import_aliases(source);
    let mut pending_directive = false;
    for child in source.children() {
        let kind = child.kind();
        if kind == "comment" {
            let comment = child.text();
            if is_link_or_export_directive(&comment) {
                pending_directive = true;
                collect_directive_identifiers(&comment, &mut facts.directive_roots);
            }
            continue;
        }
        if !child.is_named() {
            continue;
        }
        let has_directive = std::mem::take(&mut pending_directive);
        match kind.as_ref() {
            "package_clause" | "import_declaration" => {}
            "function_declaration" => {
                let Some(name_node) = child.field("name") else {
                    continue;
                };
                let name = name_node.text().into_owned();
                if name == "init" {
                    facts.has_init = true;
                    collect_go_refs(
                        &child,
                        Some(name_node.node_id()),
                        &mut facts.top_level_mentions,
                    );
                    continue;
                }
                let mut references = HashSet::new();
                collect_go_refs(&child, Some(name_node.node_id()), &mut references);
                facts.definitions.push(GoDefinition {
                    is_exported: is_go_exported(&name),
                    name: name.clone(),
                    line: name_node.start_pos().line() + 1,
                    is_type: false,
                    has_directive,
                    references,
                });
                if pass_through_check == PassThroughCheck::Enabled
                    && !has_directive
                    && let Some(pt) = detect_function_pass_through(&child, &name, &import_aliases)
                {
                    facts.pass_throughs.push(pt);
                }
            }
            "type_declaration" => {
                for spec in child.named_children() {
                    if !matches!(spec.kind().as_ref(), "type_spec" | "type_alias") {
                        continue;
                    }
                    let Some(name_node) = spec.field("name") else {
                        continue;
                    };
                    let name = name_node.text().into_owned();
                    facts.type_names.insert(name.clone());
                    let mut references = HashSet::new();
                    collect_go_refs(&spec, Some(name_node.node_id()), &mut references);
                    facts.definitions.push(GoDefinition {
                        is_exported: is_go_exported(&name),
                        name,
                        line: name_node.start_pos().line() + 1,
                        is_type: true,
                        has_directive,
                        references,
                    });
                }
            }
            "method_declaration" => {
                if let Some(recv_type) = receiver_type_name(&child) {
                    let entry = facts.method_refs.entry(recv_type).or_default();
                    collect_go_refs(&child, None, entry);
                } else {
                    collect_go_refs(&child, None, &mut facts.top_level_mentions);
                }
                if pass_through_check == PassThroughCheck::Enabled
                    && !has_directive
                    && let Some(pt) = detect_method_pass_through(&child)
                {
                    facts.pass_throughs.push(pt);
                }
            }
            _ => {
                collect_go_refs(&child, None, &mut facts.top_level_mentions);
            }
        }
    }
}

fn collect_mentions_and_quoted(
    source: &Node<'_>,
    mentions: &mut HashMap<String, usize>,
    quoted: &mut HashSet<String>,
) {
    for node in source.dfs() {
        match node.kind().as_ref() {
            "identifier" | "type_identifier" | "field_identifier" => {
                *mentions.entry(node.text().into_owned()).or_default() += 1;
            }
            "interpreted_string_literal_content" | "raw_string_literal_content" => {
                let text = node.text();
                if !text.is_empty()
                    && text.len() <= 120
                    && text.chars().all(|ch| ch.is_alphanumeric() || ch == '_')
                {
                    quoted.insert(text.into_owned());
                }
            }
            _ => {}
        }
    }
}

/// Package-level metadata passed from `go_graph` into symbol reachability and pass-through checks.
pub(super) struct GoPackageMeta {
    pub(super) is_internal: bool,
    pub(super) module_package_count: usize,
    pub(super) has_importers: bool,
}

/// Computes Go `unreferenced` and `pass-through` findings across surveyed Go files.
pub(super) fn symbol_findings(
    files: &[super::go_graph::GoFile],
    package_meta: &HashMap<&PathBuf, GoPackageMeta>,
) -> Vec<Finding> {
    let mut prod_mentions: HashMap<&str, usize> = HashMap::new();
    let mut test_mentions: HashMap<&str, usize> = HashMap::new();
    let mut prod_quoted: HashSet<&str> = HashSet::new();
    let mut test_quoted: HashSet<&str> = HashSet::new();
    for file in files {
        for (name, count) in &file.facts.mentions {
            if file.production {
                *prod_mentions.entry(name.as_str()).or_default() += count;
            } else {
                *test_mentions.entry(name.as_str()).or_default() += count;
            }
        }
        if file.production {
            prod_quoted.extend(file.facts.quoted.iter().map(String::as_str));
        } else {
            test_quoted.extend(file.facts.quoted.iter().map(String::as_str));
        }
    }

    let mut groups: HashMap<(&PathBuf, &str), Vec<usize>> = HashMap::new();
    for (idx, file) in files.iter().enumerate() {
        if file.production
            && !file.facts.generated_or_vendor
            && !file.facts.build_ignored
            && !file.facts.package_name.is_empty()
            && !file.facts.package_name.ends_with("_test")
        {
            groups
                .entry((&file.directory, file.facts.package_name.as_str()))
                .or_default()
                .push(idx);
        }
    }

    let mut ordered_groups: Vec<_> = groups.into_iter().collect();
    ordered_groups.sort_by_key(|(key, _)| *key);

    let mut findings = Vec::new();
    for ((dir, package_name), file_indices) in ordered_groups {
        check_package_group(
            files,
            &file_indices,
            package_name,
            package_meta.get(dir),
            &prod_mentions,
            &test_mentions,
            &prod_quoted,
            &test_quoted,
            &mut findings,
        );
    }
    findings
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal package grouping pass combining production and test symbol indexes."
)]
fn check_package_group(
    files: &[super::go_graph::GoFile],
    file_indices: &[usize],
    package_name: &str,
    meta: Option<&GoPackageMeta>,
    prod_mentions: &HashMap<&str, usize>,
    test_mentions: &HashMap<&str, usize>,
    prod_quoted: &HashSet<&str>,
    test_quoted: &HashSet<&str>,
    findings: &mut Vec<Finding>,
) {
    let export_scope = if package_name == "main" {
        PackageExportScope::Main
    } else if meta
        .is_some_and(|m| m.is_internal && (m.module_package_count >= 2 || m.has_importers))
    {
        PackageExportScope::Internal
    } else {
        PackageExportScope::PublicLibrary
    };
    let pass_through_scope = if package_name == "main" {
        PackageExportScope::Main
    } else if meta.is_some_and(|m| m.is_internal) {
        PackageExportScope::Internal
    } else {
        PackageExportScope::PublicLibrary
    };

    let mut package_types: HashSet<&str> = HashSet::new();
    let mut package_mentions: HashMap<&str, usize> = HashMap::new();
    let mut package_top_mentions: HashSet<&str> = HashSet::new();
    let mut package_method_refs: HashMap<&str, HashSet<&str>> = HashMap::new();
    let mut defs: Vec<(usize, &GoDefinition)> = Vec::new();

    for &file_idx in file_indices {
        let file = &files[file_idx];
        package_types.extend(file.facts.type_names.iter().map(String::as_str));
        for (name, count) in &file.facts.mentions {
            *package_mentions.entry(name.as_str()).or_default() += count;
        }
        package_top_mentions.extend(
            file.facts
                .top_level_mentions
                .iter()
                .chain(&file.facts.directive_roots)
                .map(String::as_str),
        );
        for (recv, refs) in &file.facts.method_refs {
            package_method_refs
                .entry(recv.as_str())
                .or_default()
                .extend(refs.iter().map(String::as_str));
        }
        for def in &file.facts.definitions {
            defs.push((file_idx, def));
        }
    }

    collect_package_pass_throughs(
        files,
        file_indices,
        &package_types,
        pass_through_scope,
        findings,
    );
    collect_package_unreferenced(
        files,
        &defs,
        &package_mentions,
        &mut package_top_mentions,
        &package_method_refs,
        prod_mentions,
        test_mentions,
        prod_quoted,
        test_quoted,
        export_scope,
        findings,
    );
}

fn collect_package_pass_throughs(
    files: &[super::go_graph::GoFile],
    file_indices: &[usize],
    package_types: &HashSet<&str>,
    scope: PackageExportScope,
    findings: &mut Vec<Finding>,
) {
    for &file_idx in file_indices {
        let file = &files[file_idx];
        for pt in &file.facts.pass_throughs {
            if !pt.is_method
                && (package_types.contains(pt.callee.as_str())
                    || pt.return_type_text.as_deref() == Some(pt.callee.as_str())
                    || (pt.is_exported
                        && pt.callee_is_selector
                        && scope == PackageExportScope::PublicLibrary))
            {
                continue;
            }
            let evidence = if pt.is_method {
                format!(
                    "Method `{}` only forwards its parameters to `{}` on the same receiver.",
                    pt.name, pt.callee
                )
            } else {
                format!(
                    "Function `{}` only forwards its parameters to `{}`.",
                    pt.name, pt.callee
                )
            };
            findings.push(Finding {
                kind: UntangleKind::PassThrough,
                key: format!("{}\n{}", file.key(), pt.name),
                places: vec![FindingPlace::line(&file.shown, pt.line)],
                evidence,
                weight: 1,
            });
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal package reachability pass combining per-package and project-wide indexes."
)]
fn collect_package_unreferenced<'a>(
    files: &[super::go_graph::GoFile],
    defs: &[(usize, &GoDefinition)],
    package_mentions: &HashMap<&str, usize>,
    package_top_mentions: &mut HashSet<&'a str>,
    package_method_refs: &HashMap<&str, HashSet<&'a str>>,
    prod_mentions: &HashMap<&str, usize>,
    test_mentions: &HashMap<&str, usize>,
    prod_quoted: &HashSet<&str>,
    test_quoted: &HashSet<&str>,
    scope: PackageExportScope,
    findings: &mut Vec<Finding>,
) {
    if defs.is_empty() {
        return;
    }
    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
    for (slot, (_, def)) in defs.iter().enumerate() {
        by_name.entry(def.name.as_str()).or_default().push(slot);
    }
    for (recv, refs) in package_method_refs {
        if !by_name.contains_key(recv) {
            package_top_mentions.extend(refs.iter().copied());
        }
    }

    let mut prod_live = vec![false; defs.len()];
    let mut prod_queue = VecDeque::new();
    let mut direct_test_ref = vec![false; defs.len()];
    for (slot, (_, def)) in defs.iter().enumerate() {
        let name = def.name.as_str();
        let prod_total = prod_mentions.get(name).copied().unwrap_or(0);
        let in_pkg = package_mentions.get(name).copied().unwrap_or(0);
        let mentioned_outside_pkg_prod = prod_total > in_pkg;
        let mentioned_in_tests =
            test_mentions.get(name).copied().unwrap_or(0) > 0 || test_quoted.contains(name);
        let exported_prod_root = def.is_exported
            && (scope == PackageExportScope::PublicLibrary || mentioned_outside_pkg_prod);
        let prod_root = name == "main"
            || name == "init"
            || name == "_"
            || def.has_directive
            || exported_prod_root
            || (!def.is_exported && mentioned_outside_pkg_prod)
            || prod_quoted.contains(name)
            || package_top_mentions.contains(name);
        if prod_root {
            prod_live[slot] = true;
            prod_queue.push_back(slot);
        } else if mentioned_in_tests {
            direct_test_ref[slot] = true;
        }
    }

    propagate_go_refs(
        defs,
        &by_name,
        package_method_refs,
        &mut prod_live,
        &mut prod_queue,
    );
    let mut test_live = prod_live.clone();
    let mut test_queue = VecDeque::new();
    for (slot, &is_test_root) in direct_test_ref.iter().enumerate() {
        if is_test_root && !test_live[slot] {
            test_live[slot] = true;
            test_queue.push_back(slot);
        }
    }
    propagate_go_refs(
        defs,
        &by_name,
        package_method_refs,
        &mut test_live,
        &mut test_queue,
    );

    for (slot, (file_idx, def)) in defs.iter().enumerate() {
        if prod_live[slot] {
            continue;
        }
        let file = &files[*file_idx];
        if direct_test_ref[slot] {
            findings.push(Finding {
                kind: UntangleKind::TestOnlyHelper,
                key: format!("{}\n{}", file.key(), def.name),
                places: vec![FindingPlace::line(&file.shown, def.line)],
                evidence: format!(
                    "Production definition `{}` is only referenced by test files.",
                    def.name
                ),
                weight: 1,
            });
        } else if !test_live[slot] {
            let scope_note = if def.is_exported && scope != PackageExportScope::Main {
                "in the surveyed Go packages"
            } else {
                "in this Go package"
            };
            findings.push(Finding {
                kind: UntangleKind::Unreferenced,
                key: format!("{}\n{}", file.key(), def.name),
                places: vec![FindingPlace::line(&file.shown, def.line)],
                evidence: format!("No live code path {scope_note} reaches `{}`.", def.name),
                weight: 1,
            });
        }
    }
}

fn propagate_go_refs(
    defs: &[(usize, &GoDefinition)],
    by_name: &HashMap<&str, Vec<usize>>,
    package_method_refs: &HashMap<&str, HashSet<&str>>,
    live: &mut [bool],
    queue: &mut VecDeque<usize>,
) {
    while let Some(slot) = queue.pop_front() {
        let (_, def) = defs[slot];
        for reference in &def.references {
            if let Some(targets) = by_name.get(reference.as_str()) {
                for &target in targets {
                    if !live[target] {
                        live[target] = true;
                        queue.push_back(target);
                    }
                }
            }
        }
        if def.is_type
            && let Some(refs) = package_method_refs.get(def.name.as_str())
        {
            for &reference in refs {
                if let Some(targets) = by_name.get(reference) {
                    for &target in targets {
                        if !live[target] {
                            live[target] = true;
                            queue.push_back(target);
                        }
                    }
                }
            }
        }
    }
}

fn is_go_exported(name: &str) -> bool {
    name.chars().next().is_some_and(char::is_uppercase)
}

fn is_generated_or_vendor(path: &Path, text: &str) -> bool {
    let has_dir = path
        .components()
        .filter_map(|part| part.as_os_str().to_str())
        .any(|part| matches!(part, "vendor" | "third_party" | "generated" | "testdata"));
    if has_dir {
        return true;
    }
    let name = path
        .file_name()
        .and_then(|part| part.to_str())
        .unwrap_or("");
    if name.ends_with(".pb.go")
        || name.ends_with("_gen.go")
        || name.ends_with("_string.go")
        || name.starts_with("mock_")
        || name == "wire_gen.go"
    {
        return true;
    }
    text.lines().take(20).any(|line| {
        let trimmed = line.trim();
        trimmed.starts_with("//")
            && trimmed.contains("Code generated")
            && trimmed.contains("DO NOT EDIT")
    })
}

fn is_build_ignored(text: &str) -> bool {
    text.lines().take(10).any(|line| {
        let trimmed = line.trim();
        trimmed.starts_with("//go:build")
            && (trimmed.contains("ignore") || trimmed.contains("tools"))
            || trimmed.starts_with("// +build")
                && (trimmed.contains("ignore") || trimmed.contains("tools"))
    })
}

fn is_link_or_export_directive(comment: &str) -> bool {
    let trimmed = comment.trim();
    trimmed.starts_with("//go:linkname") || trimmed.starts_with("//export ")
}

fn collect_directive_identifiers(comment: &str, out: &mut HashSet<String>) {
    for token in comment
        .trim_start_matches('/')
        .split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
    {
        if !token.is_empty() && token != "go" && token != "linkname" && token != "export" {
            out.insert(token.to_owned());
        }
    }
}

fn collect_go_refs(node: &Node<'_>, skip_id: Option<usize>, out: &mut HashSet<String>) {
    for item in node.dfs() {
        if skip_id.is_some_and(|id| item.node_id() == id) {
            continue;
        }
        if matches!(
            item.kind().as_ref(),
            "identifier" | "type_identifier" | "field_identifier"
        ) {
            out.insert(item.text().into_owned());
        }
    }
}

fn receiver_type_name(method: &Node<'_>) -> Option<String> {
    let receiver = method.field("receiver")?;
    let param = receiver
        .named_children()
        .find(|child| child.kind() == "parameter_declaration")?;
    let ty = param.field("type")?;
    extract_base_type_ident(&ty)
}

fn extract_base_type_ident(node: &Node<'_>) -> Option<String> {
    match node.kind().as_ref() {
        "type_identifier" => Some(node.text().into_owned()),
        "pointer_type" => node
            .named_children()
            .next()
            .and_then(|inner| extract_base_type_ident(&inner)),
        "generic_type" => node
            .field("type")
            .and_then(|inner| extract_base_type_ident(&inner)),
        _ => None,
    }
}

struct GoParam {
    name: String,
    is_variadic: bool,
}

fn extract_go_params(func: &Node<'_>) -> Option<Vec<GoParam>> {
    let params_node = func.field("parameters")?;
    let mut params = Vec::new();
    for child in params_node.named_children() {
        match child.kind().as_ref() {
            "comment" => {}
            "parameter_declaration" => {
                let names: Vec<_> = child.field_children("name").collect();
                if names.is_empty() {
                    return None;
                }
                for name in names {
                    let text = name.text();
                    if text == "_" {
                        return None;
                    }
                    params.push(GoParam {
                        name: text.into_owned(),
                        is_variadic: false,
                    });
                }
            }
            "variadic_parameter_declaration" => {
                let name = child.field("name")?;
                let text = name.text();
                if text == "_" {
                    return None;
                }
                params.push(GoParam {
                    name: text.into_owned(),
                    is_variadic: true,
                });
            }
            _ => return None,
        }
    }
    (!params.is_empty()).then_some(params)
}

fn single_go_body_call<'t>(func: &Node<'t>) -> Option<Node<'t>> {
    let body = func.field("body")?;
    if body.kind() != "block" {
        return None;
    }
    let stmts_holder = body
        .named_children()
        .filter(|child| child.kind() != "comment")
        .collect::<Vec<_>>();
    if stmts_holder.len() != 1 {
        return None;
    }
    let stmt = if stmts_holder[0].kind() == "statement_list" {
        let items: Vec<_> = stmts_holder[0]
            .named_children()
            .filter(|child| child.kind() != "comment")
            .collect();
        if items.len() != 1 {
            return None;
        }
        items.into_iter().next()?
    } else {
        stmts_holder.into_iter().next()?
    };

    let expr = match stmt.kind().as_ref() {
        "return_statement" => {
            let list = stmt
                .named_children()
                .find(|child| child.kind() == "expression_list")?;
            let exprs: Vec<_> = list
                .named_children()
                .filter(|child| child.kind() != "comment")
                .collect();
            if exprs.len() != 1 {
                return None;
            }
            exprs.into_iter().next()?
        }
        "expression_statement" => {
            let exprs: Vec<_> = stmt
                .named_children()
                .filter(|child| child.kind() != "comment")
                .collect();
            if exprs.len() != 1 {
                return None;
            }
            exprs.into_iter().next()?
        }
        _ => return None,
    };

    (expr.kind() == "call_expression").then_some(expr)
}

fn go_args_match_params(call: &Node<'_>, params: &[GoParam]) -> bool {
    let Some(args_node) = call.field("arguments") else {
        return false;
    };
    let args: Vec<_> = args_node
        .named_children()
        .filter(|child| child.kind() != "comment")
        .collect();
    if args.len() != params.len() {
        return false;
    }
    params.iter().zip(&args).all(|(param, arg)| {
        if param.is_variadic {
            arg.kind() == "variadic_argument"
                && arg
                    .named_children()
                    .find(|child| child.kind() != "comment")
                    .is_some_and(|inner| inner.kind() == "identifier" && inner.text() == param.name)
        } else {
            arg.kind() == "identifier" && arg.text() == param.name
        }
    })
}

fn go_import_aliases(source: &Node<'_>) -> HashSet<String> {
    let mut aliases = HashSet::new();
    for (explicit, import_path) in native_code::go_imports(source) {
        if let Some(alias) = explicit {
            if !matches!(alias.as_str(), "_" | ".") {
                aliases.insert(alias);
            }
            continue;
        }
        let segment = import_path
            .rsplit('/')
            .find(|part| {
                !(part.starts_with('v')
                    && part.len() > 1
                    && part[1..].chars().all(|ch| ch.is_ascii_digit()))
            })
            .unwrap_or(&import_path);
        if !segment.is_empty() {
            aliases.insert(segment.to_owned());
            if let Some((_, tail)) = segment.rsplit_once('-')
                && !tail.is_empty()
            {
                aliases.insert(tail.to_owned());
            }
        }
    }
    aliases
}

fn detect_function_pass_through(
    func: &Node<'_>,
    own_name: &str,
    import_aliases: &HashSet<String>,
) -> Option<GoPassThrough> {
    if matches!(own_name, "main" | "init" | "_") || func.field("type_parameters").is_some() {
        return None;
    }
    let params = extract_go_params(func)?;
    let call = single_go_body_call(func)?;
    if call.field("type_arguments").is_some() || !go_args_match_params(&call, &params) {
        return None;
    }
    let callee = call.field("function")?;
    let (callee_text, callee_is_selector) = match callee.kind().as_ref() {
        "identifier" => {
            let name = callee.text();
            if name == own_name
                || GO_PREDECLARED.contains(&name.as_ref())
                || params.iter().any(|param| param.name == name.as_ref())
            {
                return None;
            }
            (name.into_owned(), false)
        }
        "selector_expression" => {
            let root = go_root_operand(&callee)?;
            if root.kind() != "identifier"
                || !import_aliases.contains(root.text().as_ref())
                || params
                    .iter()
                    .any(|param| param.name == root.text().as_ref())
            {
                return None;
            }
            (callee.text().into_owned(), true)
        }
        _ => return None,
    };
    let return_type_text = func.field("result").map(|res| res.text().into_owned());
    let line = func.field("name")?.start_pos().line() + 1;
    Some(GoPassThrough {
        line,
        name: own_name.to_owned(),
        callee: callee_text,
        callee_is_selector,
        is_method: false,
        is_exported: is_go_exported(own_name),
        return_type_text,
    })
}

fn detect_method_pass_through(method: &Node<'_>) -> Option<GoPassThrough> {
    let name_node = method.field("name")?;
    let own_name = name_node.text();
    if own_name == "_" || GO_STD_INTERFACE_METHODS.contains(&own_name.as_ref()) {
        return None;
    }
    let receiver = method.field("receiver")?;
    let recv_param = receiver
        .named_children()
        .find(|child| child.kind() == "parameter_declaration")?;
    let recv_name = recv_param.field("name")?.text();
    if recv_name == "_" {
        return None;
    }
    let params = extract_go_params(method)?;
    let call = single_go_body_call(method)?;
    if call.field("type_arguments").is_some() || !go_args_match_params(&call, &params) {
        return None;
    }
    let callee = call.field("function")?;
    if callee.kind() != "selector_expression" {
        return None;
    }
    let operand = callee.field("operand")?;
    let field = callee.field("field")?;
    if operand.kind() != "identifier" || operand.text() != recv_name || field.text() == own_name {
        return None;
    }
    let is_exported = is_go_exported(&own_name);
    Some(GoPassThrough {
        line: name_node.start_pos().line() + 1,
        name: own_name.into_owned(),
        callee: field.text().into_owned(),
        callee_is_selector: true,
        is_method: true,
        is_exported,
        return_type_text: None,
    })
}

fn go_root_operand<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    let mut current = node.clone();
    while current.kind() == "selector_expression" {
        current = current.field("operand")?;
    }
    Some(current)
}
