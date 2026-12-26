//! Prefilter tokens of rule documents, shared by build.rs and `xpd author`.
//!
//! A rule document runs on a file only when, for every token group extracted from its `rule`,
//! the file text contains at least one token of the group. A document with no groups runs on
//! every file, and a group of one generic token such as `df` or `in` filters almost nothing.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::pack_names::is_generic_token;

/// Root-node dispatch filter extracted conservatively from one Python rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NodeDispatch {
    Any,
    Call(Vec<String>),
    CallOrAliasedFrom { names: Vec<String>, module: String },
    Attr(Vec<String>),
    AttrParentAttr(Vec<String>),
    AttrObjectModule(String),
    AttrOrFromImport { names: Vec<String>, module: String },
    Kwarg(Vec<String>),
    DottedName(Vec<String>),
    Ident(Vec<String>),
}

/// The Rust literal of the node dispatch filter for each document, as `RuleSource::doc_dispatch` holds them.
pub(crate) fn doc_dispatch_literal(
    documents: &[Value],
    pack_utils: &BTreeMap<String, Value>,
) -> String {
    let render = |variant: &str, names: &[String]| {
        let items: Vec<String> = names.iter().map(|tok| format!("{tok:?}")).collect();
        format!(
            "crate::rule::NodeDispatchRef::{variant}(&[{}])",
            items.join(", ")
        )
    };
    documents
        .iter()
        .map(|doc| match extract_doc_dispatch(doc, pack_utils) {
            NodeDispatch::Any => "crate::rule::NodeDispatchRef::Any".to_owned(),
            NodeDispatch::Call(names) => render("Call", &names),
            NodeDispatch::CallOrAliasedFrom { names, module } => {
                let items: Vec<String> = names.iter().map(|tok| format!("{tok:?}")).collect();
                format!(
                    "crate::rule::NodeDispatchRef::CallOrAliasedFrom {{ names: &[{}], module: {module:?} }}",
                    items.join(", ")
                )
            }
            NodeDispatch::Attr(names) => render("Attr", &names),
            NodeDispatch::AttrParentAttr(names) => render("AttrParentAttr", &names),
            NodeDispatch::AttrObjectModule(module) => {
                format!("crate::rule::NodeDispatchRef::AttrObjectModule({module:?})")
            }
            NodeDispatch::AttrOrFromImport { names, module } => {
                let items: Vec<String> = names.iter().map(|tok| format!("{tok:?}")).collect();
                format!(
                    "crate::rule::NodeDispatchRef::AttrOrFromImport {{ names: &[{}], module: {module:?} }}",
                    items.join(", ")
                )
            }
            NodeDispatch::Kwarg(names) => render("Kwarg", &names),
            NodeDispatch::DottedName(names) => render("DottedName", &names),
            NodeDispatch::Ident(names) => render("Ident", &names),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Clone, Copy)]
struct RuleScope<'a> {
    owner: Option<&'a str>,
    own_utils: Option<&'a serde_json::Map<String, Value>>,
    pack_utils: &'a BTreeMap<String, Value>,
    constraints: Option<&'a serde_json::Map<String, Value>>,
    formal_params: Option<&'a [Value]>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ActiveUtil<'a> {
    Local(Option<&'a str>, &'a str),
    Global(&'a str),
}

struct ResolvedMatch<'a> {
    key: ActiveUtil<'a>,
    node: &'a Value,
    scope: RuleScope<'a>,
}

impl<'a> RuleScope<'a> {
    fn for_document(doc: &'a Value, pack_utils: &'a BTreeMap<String, Value>) -> Self {
        Self {
            owner: None,
            own_utils: doc.get("utils").and_then(Value::as_object),
            pack_utils,
            constraints: doc.get("constraints").and_then(Value::as_object),
            formal_params: None,
        }
    }

    fn without_constraints(self) -> Self {
        Self {
            constraints: None,
            ..self
        }
    }

    fn is_formal_param(self, name: &str) -> bool {
        self.formal_params
            .is_some_and(|params| params.iter().any(|param| param.as_str() == Some(name)))
    }

    fn resolve_match(self, name: &'a str) -> Option<ResolvedMatch<'a>> {
        if self.is_formal_param(name) {
            return None;
        }
        if let Some(local) = self.own_utils.and_then(|map| map.get(name)) {
            return Some(ResolvedMatch {
                key: ActiveUtil::Local(self.owner, name),
                node: local,
                scope: self,
            });
        }
        let global = self.pack_utils.get(name)?;
        let obj = global.as_object()?;
        let (node, own_utils, constraints) = if let Some(rule) = obj.get("rule") {
            if obj
                .get("arguments")
                .and_then(Value::as_array)
                .is_some_and(|args| !args.is_empty())
            {
                return None;
            }
            (
                rule,
                obj.get("utils").and_then(Value::as_object),
                obj.get("constraints").and_then(Value::as_object),
            )
        } else {
            (global, None, None)
        };
        Some(ResolvedMatch {
            key: ActiveUtil::Global(name),
            node,
            scope: Self {
                owner: Some(name),
                own_utils,
                pack_utils: self.pack_utils,
                constraints,
                formal_params: None,
            },
        })
    }

    fn resolve_call(self, name: &'a str, args: &'a Value) -> Option<ResolvedMatch<'a>> {
        let global = self.pack_utils.get(name)?;
        let obj = global.as_object()?;
        let rule = obj.get("rule")?;
        let params = obj.get("arguments").and_then(Value::as_array)?.as_slice();
        let given = args.as_object()?;
        if params.is_empty()
            || given.len() != params.len()
            || !given.keys().all(|key| {
                params
                    .iter()
                    .any(|param| param.as_str() == Some(key.as_str()))
            })
            || !given.values().all(Value::is_object)
        {
            return None;
        }
        Some(ResolvedMatch {
            key: ActiveUtil::Global(name),
            node: rule,
            scope: Self {
                owner: Some(name),
                own_utils: obj.get("utils").and_then(Value::as_object),
                pack_utils: self.pack_utils,
                constraints: obj.get("constraints").and_then(Value::as_object),
                formal_params: Some(params),
            },
        })
    }
}

/// Extracts a conservative Python root-node dispatch set for one document.
pub(crate) fn extract_doc_dispatch(
    doc: &Value,
    pack_utils: &BTreeMap<String, Value>,
) -> NodeDispatch {
    if doc.get("language").and_then(Value::as_str) != Some("python") {
        return NodeDispatch::Any;
    }
    let Some(rule) = doc.get("rule") else {
        return NodeDispatch::Any;
    };
    let scope = RuleScope::for_document(doc, pack_utils);
    let mut seen = BTreeSet::new();
    extract_rule_dispatch(rule, scope, None, &mut seen)
}

fn intersect_name_lists(mut xs: Vec<String>, mut ys: Vec<String>) -> Vec<String> {
    let yset: BTreeSet<&str> = ys.iter().map(String::as_str).collect();
    let mut inter: Vec<String> = xs
        .iter()
        .filter(|x| yset.contains(x.as_str()))
        .cloned()
        .collect();
    if !inter.is_empty() {
        inter.sort();
        inter.dedup();
        inter
    } else if xs.len() <= ys.len() {
        xs.sort();
        xs.dedup();
        xs
    } else {
        ys.sort();
        ys.dedup();
        ys
    }
}

fn intersect_dispatch(a: NodeDispatch, b: NodeDispatch) -> NodeDispatch {
    match (a, b) {
        (NodeDispatch::Any, other) | (other, NodeDispatch::Any) => other,
        (NodeDispatch::Call(xs), NodeDispatch::Call(ys)) => {
            NodeDispatch::Call(intersect_name_lists(xs, ys))
        }
        (NodeDispatch::Call(xs), NodeDispatch::CallOrAliasedFrom { .. })
        | (NodeDispatch::CallOrAliasedFrom { .. }, NodeDispatch::Call(xs)) => {
            NodeDispatch::Call(xs)
        }
        (NodeDispatch::Attr(xs), NodeDispatch::Attr(ys)) => {
            NodeDispatch::Attr(intersect_name_lists(xs, ys))
        }
        (NodeDispatch::AttrParentAttr(xs), NodeDispatch::AttrParentAttr(ys)) => {
            NodeDispatch::AttrParentAttr(intersect_name_lists(xs, ys))
        }
        (NodeDispatch::AttrParentAttr(xs), NodeDispatch::Attr(ys))
        | (NodeDispatch::Attr(ys), NodeDispatch::AttrParentAttr(xs)) => {
            if xs.len() <= ys.len() {
                NodeDispatch::AttrParentAttr(xs)
            } else {
                NodeDispatch::Attr(ys)
            }
        }
        (NodeDispatch::AttrObjectModule(m), NodeDispatch::Attr(xs))
        | (NodeDispatch::Attr(xs), NodeDispatch::AttrObjectModule(m)) => {
            if xs.len() > 8 {
                NodeDispatch::AttrObjectModule(m)
            } else {
                NodeDispatch::Attr(xs)
            }
        }
        (NodeDispatch::AttrObjectModule(m), NodeDispatch::AttrObjectModule(_)) => {
            NodeDispatch::AttrObjectModule(m)
        }
        (NodeDispatch::Kwarg(xs), NodeDispatch::Kwarg(ys)) => {
            NodeDispatch::Kwarg(intersect_name_lists(xs, ys))
        }
        (NodeDispatch::DottedName(xs), NodeDispatch::DottedName(ys)) => {
            NodeDispatch::DottedName(intersect_name_lists(xs, ys))
        }
        (NodeDispatch::Ident(xs), NodeDispatch::Ident(ys)) => {
            NodeDispatch::Ident(intersect_name_lists(xs, ys))
        }
        _ => NodeDispatch::Any,
    }
}

fn is_plain_ident(text: &str) -> bool {
    let bytes = text.as_bytes();
    !bytes.is_empty()
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'_')
}

fn single_metavar_name(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('$')?;
    if rest.is_empty() || rest.starts_with('$') || rest.starts_with('_') {
        return None;
    }
    rest.bytes()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        .then_some(rest)
}

fn constrained_end_idents(
    metavar: &str,
    constraints: Option<&serde_json::Map<String, Value>>,
) -> Option<Vec<String>> {
    let constraint = constraints?.get(metavar)?.as_object()?;
    if let Some(rx) = constraint.get("regex").and_then(Value::as_str) {
        return regex_end_ident_alternatives(rx);
    }
    if let Some(pat) = constraint.get("pattern").and_then(Value::as_str) {
        let leaf = pat.trim().rsplit('.').next()?;
        if is_plain_ident(leaf) {
            return Some(vec![leaf.to_owned()]);
        }
    }
    None
}

fn regex_end_ident_alternatives(rx: &str) -> Option<Vec<String>> {
    if !rx.is_ascii() || rx.contains("(?i") {
        return None;
    }
    let body = rx.strip_suffix('$')?;
    if body.ends_with('\\') {
        return None;
    }
    let body = body
        .strip_prefix(r"(^|\.)")
        .or_else(|| body.strip_prefix(r"(?:^|\.)"))
        .or_else(|| body.strip_prefix(r"\."))
        .or_else(|| body.strip_prefix('^'))?;
    let last_ident = |escaped: &str| -> Option<String> {
        let unescaped = escaped.replace(r"\.", ".");
        if unescaped.is_empty()
            || !unescaped
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
        {
            return None;
        }
        let leaf = unescaped.rsplit('.').next()?;
        is_plain_ident(leaf).then(|| leaf.to_owned())
    };
    expand_regex_alternatives(body, last_ident)
}

fn expand_regex_alternatives(
    body: &str,
    parse: impl Fn(&str) -> Option<String>,
) -> Option<Vec<String>> {
    if let (Some(open), Some(close)) = (body.find('('), body.rfind(')'))
        && open < close
    {
        let prefix = &body[..open];
        let inner = &body[open + 1..close];
        let suffix = &body[close + 1..];
        if inner.contains('(')
            || inner.contains(')')
            || prefix.contains('|')
            || suffix.contains('|')
        {
            return None;
        }
        let inner_stripped = inner.strip_prefix("?:").unwrap_or(inner);
        let mut out = BTreeSet::new();
        for alt in inner_stripped.split('|') {
            let combined = format!("{prefix}{alt}{suffix}");
            out.insert(parse(&combined)?);
            if out.len() > 64 {
                return None;
            }
        }
        return (!out.is_empty()).then(|| out.into_iter().collect());
    }
    if body.contains('(') || body.contains(')') {
        return None;
    }
    let mut out = BTreeSet::new();
    for alt in body.split('|') {
        out.insert(parse(alt)?);
        if out.len() > 64 {
            return None;
        }
    }
    (!out.is_empty()).then(|| out.into_iter().collect())
}

fn skip_quoted(bytes: &[u8], mut i: usize) -> usize {
    let quote = bytes[i];
    let triple = bytes.get(i..i + 3) == Some(&[quote, quote, quote]);
    i += if triple { 3 } else { 1 };
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
        } else if triple {
            if bytes.get(i..i + 3) == Some(&[quote, quote, quote]) {
                return i + 3;
            }
            i += 1;
        } else if bytes[i] == quote {
            return i + 1;
        } else {
            i += 1;
        }
    }
    i
}

fn find_matching_open_paren(pat: &str) -> Option<usize> {
    let bytes = pat.as_bytes();
    if bytes.last() != Some(&b')') {
        return None;
    }
    let mut i = 0;
    let mut stack: Vec<(u8, usize)> = Vec::new();
    let mut top_open: Option<usize> = None;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' | b'"' => i = skip_quoted(bytes, i),
            b'(' | b'[' | b'{' => {
                if stack.is_empty() {
                    top_open = Some(i);
                }
                stack.push((bytes[i], i));
                i += 1;
            }
            b')' | b']' | b'}' => {
                let (open_ch, _) = stack.pop()?;
                let matches = matches!(
                    (open_ch, bytes[i]),
                    (b'(', b')') | (b'[', b']') | (b'{', b'}')
                );
                if !matches {
                    return None;
                }
                if stack.is_empty() && i + 1 == bytes.len() {
                    return if open_ch == b'(' { top_open } else { None };
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

fn callee_expr_is_clean_chain(expr: &str) -> bool {
    let bytes = expr.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let mut i = 0;
    let mut depth: usize = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' | b'"' => {
                if depth == 0 {
                    return false;
                }
                i = skip_quoted(bytes, i);
            }
            b'(' | b'[' | b'{' => {
                depth += 1;
                i += 1;
            }
            b')' | b']' | b'}' => {
                depth = depth.checked_sub(1).unwrap_or(usize::MAX);
                if depth == usize::MAX {
                    return false;
                }
                i += 1;
            }
            b if depth == 0 => {
                if !(b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'$') {
                    return false;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    depth == 0
}

fn pattern_dispatch(
    pat: &str,
    constraints: Option<&serde_json::Map<String, Value>>,
) -> NodeDispatch {
    let trimmed = pat.trim();
    if let Some(open) = find_matching_open_paren(trimmed) {
        let callee_expr = trimmed[..open].trim();
        if callee_expr_is_clean_chain(callee_expr) {
            let bytes = callee_expr.as_bytes();
            let mut leaf_start = bytes.len();
            while leaf_start > 0
                && (bytes[leaf_start - 1].is_ascii_alphanumeric()
                    || bytes[leaf_start - 1] == b'_'
                    || bytes[leaf_start - 1] == b'$')
            {
                leaf_start -= 1;
            }
            let valid_boundary = leaf_start == 0 || bytes[leaf_start - 1] == b'.';
            if valid_boundary && leaf_start < bytes.len() {
                let leaf = &callee_expr[leaf_start..];
                if let Some(mv) = single_metavar_name(leaf) {
                    if let Some(alts) = constrained_end_idents(mv, constraints) {
                        return NodeDispatch::Call(alts);
                    }
                } else if is_plain_ident(leaf) {
                    return NodeDispatch::Call(vec![leaf.to_owned()]);
                }
            }
        }
        return NodeDispatch::Any;
    }
    if trimmed.contains('.')
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'$')
        && let Some((_, leaf)) = trimmed.rsplit_once('.')
    {
        if let Some(mv) = single_metavar_name(leaf) {
            if let Some(alts) = constrained_end_idents(mv, constraints) {
                return NodeDispatch::Attr(alts);
            }
        } else if is_plain_ident(leaf) {
            return NodeDispatch::Attr(vec![leaf.to_owned()]);
        }
    }
    NodeDispatch::Any
}

fn regex_exact_dotted_alternatives(rx: &str) -> Option<Vec<String>> {
    if !rx.is_ascii() || rx.contains("(?i") {
        return None;
    }
    let body = rx.strip_prefix('^')?.strip_suffix('$')?;
    if body.ends_with('\\') {
        return None;
    }
    let parse_dotted = |escaped: &str| -> Option<String> {
        let unescaped = escaped.replace(r"\.", ".");
        if unescaped.is_empty()
            || !unescaped
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
            || !unescaped.split('.').all(is_plain_ident)
        {
            return None;
        }
        Some(unescaped)
    };
    expand_regex_alternatives(body, parse_dotted)
}

fn regex_kwarg_prefix_name(rx: &str) -> Option<Vec<String>> {
    if !rx.is_ascii() || rx.contains("(?i") {
        return None;
    }
    let rest = rx.strip_prefix('^')?;
    let eq_pos = rest.find('=')?;
    let before_eq = rest[..eq_pos]
        .trim_end_matches(r"\s*")
        .trim_end_matches(r"\s+");
    if is_plain_ident(before_eq) {
        return Some(vec![before_eq.to_owned()]);
    }
    if let Some(inner) = before_eq
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        && !inner.contains('(')
        && !inner.contains(')')
    {
        let inner = inner.strip_prefix("?:").unwrap_or(inner);
        let mut out = BTreeSet::new();
        for alt in inner.split('|') {
            if !is_plain_ident(alt) {
                return None;
            }
            out.insert(alt.to_owned());
            if out.len() > 64 {
                return None;
            }
        }
        return (!out.is_empty()).then(|| out.into_iter().collect());
    }
    None
}

fn exact_anchored_dotted(rx: &str) -> Option<String> {
    let body = rx.strip_prefix('^')?.strip_suffix('$')?;
    if body.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if chars.next() != Some('.') {
                return None;
            }
            out.push('.');
        } else if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else {
            return None;
        }
    }
    out.split('.').all(is_plain_ident).then_some(out)
}

fn contains_only_module_import_guards(val: &Value, module: &str) -> bool {
    fn check(
        val: &Value,
        module: &str,
        parent_leaf: Option<(&str, &str)>,
        found: &mut bool,
    ) -> bool {
        let Some(obj) = val.as_object() else {
            return true;
        };
        if obj.get("kind").and_then(Value::as_str) == Some("aliased_import") {
            let mut matched = false;
            if let Some(items) = obj.get("all").and_then(Value::as_array) {
                for item in items {
                    if let Some(h) = item.get("has").and_then(Value::as_object)
                        && h.get("field").and_then(Value::as_str) == Some("name")
                        && let Some(rx) = h.get("regex").and_then(Value::as_str)
                        && let Some(name) = exact_anchored_dotted(rx)
                    {
                        if name == module {
                            matched = true;
                        } else if let Some((parent, leaf)) = parent_leaf
                            && name == leaf
                            && let Some(ins) = obj.get("inside").and_then(Value::as_object)
                            && ins.get("kind").and_then(Value::as_str)
                                == Some("import_from_statement")
                            && let Some(mh) = ins.get("has").and_then(Value::as_object)
                            && mh.get("field").and_then(Value::as_str) == Some("module_name")
                            && mh
                                .get("regex")
                                .and_then(Value::as_str)
                                .and_then(exact_anchored_dotted)
                                .as_deref()
                                == Some(parent)
                        {
                            matched = true;
                        }
                    }
                }
            }
            if !matched {
                return false;
            }
            *found = true;
            return true;
        }
        if obj.get("kind").and_then(Value::as_str) == Some("dotted_name")
            && let Some((parent, leaf)) = parent_leaf
            && let Some(rx) = obj.get("regex").and_then(Value::as_str)
            && exact_anchored_dotted(rx).as_deref() == Some(leaf)
            && let Some(ins) = obj.get("inside").and_then(Value::as_object)
            && ins.get("kind").and_then(Value::as_str) == Some("import_from_statement")
            && let Some(mh) = ins.get("has").and_then(Value::as_object)
            && mh.get("field").and_then(Value::as_str) == Some("module_name")
            && mh
                .get("regex")
                .and_then(Value::as_str)
                .and_then(exact_anchored_dotted)
                .as_deref()
                == Some(parent)
        {
            *found = true;
            return true;
        }
        for key in ["has", "inside"] {
            if let Some(sub) = obj.get(key)
                && !check(sub, module, parent_leaf, found)
            {
                return false;
            }
        }
        for key in ["any", "all"] {
            if let Some(arr) = obj.get(key).and_then(Value::as_array) {
                for sub in arr {
                    if !check(sub, module, parent_leaf, found) {
                        return false;
                    }
                }
            }
        }
        true
    }
    let parent_leaf = module.rsplit_once('.');
    let mut found = false;
    check(val, module, parent_leaf, &mut found) && found
}

fn extract_attr_object_module(has_obj: &serde_json::Map<String, Value>) -> Option<String> {
    let items = has_obj.get("any")?.as_array()?;
    if items.len() < 2 {
        return None;
    }
    let first = items[0].as_object()?;
    let module = exact_anchored_dotted(first.get("regex")?.as_str()?)?;
    let leaf = module.rsplit_once('.').map(|(_, l)| l);
    for branch in &items[1..] {
        let bobj = branch.as_object()?;
        if let Some(pat) = bobj.get("pattern").and_then(Value::as_str)
            && let Some(expected_leaf) = leaf
            && let Some((lhs, rhs)) = pat.split_once('.')
            && single_metavar_name(lhs).is_some()
            && rhs == expected_leaf
        {
            continue;
        }
        if bobj.get("kind").and_then(Value::as_str) == Some("identifier")
            && contains_only_module_import_guards(branch, &module)
        {
            continue;
        }
        return None;
    }
    Some(module)
}

fn extract_aliased_from_module(branch: &serde_json::Map<String, Value>) -> Option<String> {
    let items = branch.get("all")?.as_array()?;
    let mut alias_var: Option<&str> = None;
    let mut found_module: Option<String> = None;
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        if obj.get("kind").and_then(Value::as_str) == Some("identifier")
            && let Some(pat) = obj.get("pattern").and_then(Value::as_str)
            && single_metavar_name(pat).is_some()
        {
            alias_var = Some(pat);
        }
        if let Some(inside) = obj.get("inside").and_then(Value::as_object)
            && let Some(has) = inside.get("has").and_then(Value::as_object)
            && let Some(any_arr) = has.get("any").and_then(Value::as_array)
            && any_arr.len() == 1
            && let Some(imp) = any_arr[0].as_object()
            && imp.get("kind").and_then(Value::as_str) == Some("import_from_statement")
            && let Some(imp_all) = imp.get("all").and_then(Value::as_array)
        {
            let mut mod_name: Option<String> = None;
            let mut has_alias = false;
            for part in imp_all {
                let Some(h) = part.get("has").and_then(Value::as_object) else {
                    continue;
                };
                if h.get("field").and_then(Value::as_str) == Some("module_name")
                    && let Some(rx) = h.get("regex").and_then(Value::as_str)
                {
                    mod_name = exact_anchored_dotted(rx);
                } else if h.get("kind").and_then(Value::as_str) == Some("aliased_import")
                    && let Some(al_all) = h.get("all").and_then(Value::as_array)
                    && al_all.iter().any(|p| {
                        p.get("has").and_then(Value::as_object).is_some_and(|ah| {
                            ah.get("field").and_then(Value::as_str) == Some("alias")
                                && ah.get("pattern").and_then(Value::as_str) == alias_var
                        })
                    })
                {
                    has_alias = true;
                }
            }
            if has_alias {
                found_module = mod_name;
            }
        }
    }
    alias_var.and(found_module)
}

fn extract_call_fn_branch_names(
    branch: &serde_json::Map<String, Value>,
    constraints: Option<&serde_json::Map<String, Value>>,
) -> Option<Vec<String>> {
    if let Some(alts) = branch
        .get("regex")
        .and_then(Value::as_str)
        .and_then(regex_end_ident_alternatives)
    {
        return Some(alts);
    }
    if let Some(pat) = branch.get("pattern").and_then(Value::as_str) {
        let pat = pat.trim();
        if let Some(mv) = single_metavar_name(pat)
            && let Some(alts) = constrained_end_idents(mv, constraints)
        {
            return Some(alts);
        }
        if pat
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'$')
            && let Some(leaf) = pat.rsplit('.').next()
            && is_plain_ident(leaf)
        {
            return Some(vec![leaf.to_owned()]);
        }
    }
    if let Some(items) = branch.get("all").and_then(Value::as_array) {
        for sub in items {
            if let Some(sub_obj) = sub.as_object()
                && let Some(alts) = extract_call_fn_branch_names(sub_obj, constraints)
            {
                return Some(alts);
            }
        }
    }
    None
}

fn field_has_dispatch(
    has_obj: &serde_json::Map<String, Value>,
    constraints: Option<&serde_json::Map<String, Value>>,
    inherited_kind: Option<&str>,
) -> NodeDispatch {
    let field = has_obj.get("field").and_then(Value::as_str);
    if field == Some("object") && inherited_kind == Some("attribute") {
        if has_obj.get("kind").and_then(Value::as_str) == Some("attribute")
            && let Some(inner_has) = has_obj.get("has").and_then(Value::as_object)
            && inner_has.get("field").and_then(Value::as_str) == Some("attribute")
            && let Some(alts) = inner_has
                .get("regex")
                .and_then(Value::as_str)
                .and_then(regex_end_ident_alternatives)
        {
            return NodeDispatch::AttrParentAttr(alts);
        }
        if let Some(module) = extract_attr_object_module(has_obj) {
            return NodeDispatch::AttrObjectModule(module);
        }
        return NodeDispatch::Any;
    }
    let is_call_fn = field == Some("function");
    let is_attr = field == Some("attribute");
    let is_kwarg_name = field == Some("name") && inherited_kind == Some("keyword_argument");
    if !is_call_fn && !is_attr && !is_kwarg_name {
        return NodeDispatch::Any;
    }
    if is_call_fn
        && let Some(items) = has_obj.get("any").and_then(Value::as_array)
        && !items.is_empty()
    {
        let mut union = BTreeSet::new();
        let mut aliased_mod: Option<String> = None;
        let mut ok = true;
        for sub in items {
            let Some(sub_obj) = sub.as_object() else {
                ok = false;
                break;
            };
            if let Some(alts) = extract_call_fn_branch_names(sub_obj, constraints) {
                union.extend(alts);
                if union.len() > 64 {
                    ok = false;
                    break;
                }
            } else if let Some(module) = extract_aliased_from_module(sub_obj) {
                if let Some(prev) = aliased_mod.as_deref() {
                    if prev != module {
                        ok = false;
                        break;
                    }
                } else {
                    aliased_mod = Some(module);
                }
            } else {
                ok = false;
                break;
            }
        }
        if ok && !union.is_empty() {
            let names: Vec<String> = union.into_iter().collect();
            return match aliased_mod {
                Some(module) => NodeDispatch::CallOrAliasedFrom { names, module },
                None => NodeDispatch::Call(names),
            };
        }
    }
    let extracted = has_obj
        .get("regex")
        .and_then(Value::as_str)
        .and_then(regex_end_ident_alternatives)
        .or_else(|| {
            let pat = has_obj.get("pattern").and_then(Value::as_str)?.trim();
            if let Some(mv) = single_metavar_name(pat) {
                return constrained_end_idents(mv, constraints);
            }
            if pat
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'$')
            {
                let leaf = pat.rsplit('.').next()?;
                if is_plain_ident(leaf) {
                    return Some(vec![leaf.to_owned()]);
                }
            }
            None
        });
    match extracted {
        Some(alts) if is_call_fn => NodeDispatch::Call(alts),
        Some(alts) if is_attr => NodeDispatch::Attr(alts),
        Some(alts) if is_kwarg_name => NodeDispatch::Kwarg(alts),
        _ => NodeDispatch::Any,
    }
}

fn extract_direct_dispatch(
    obj: &serde_json::Map<String, Value>,
    constraints: Option<&serde_json::Map<String, Value>>,
    effective_kind: Option<&str>,
) -> NodeDispatch {
    let mut acc = NodeDispatch::Any;
    if let Some(pat) = obj.get("pattern").and_then(Value::as_str) {
        acc = intersect_dispatch(acc, pattern_dispatch(pat, constraints));
    }
    if let Some(rx) = obj.get("regex").and_then(Value::as_str) {
        match effective_kind {
            Some("dotted_name") => {
                if let Some(alts) = regex_exact_dotted_alternatives(rx) {
                    acc = intersect_dispatch(acc, NodeDispatch::DottedName(alts));
                }
            }
            Some("identifier") => {
                if let Some(alts) = regex_exact_dotted_alternatives(rx)
                    && alts.iter().all(|a| is_plain_ident(a))
                {
                    acc = intersect_dispatch(acc, NodeDispatch::Ident(alts));
                }
            }
            Some("keyword_argument") => {
                if let Some(alts) = regex_kwarg_prefix_name(rx) {
                    acc = intersect_dispatch(acc, NodeDispatch::Kwarg(alts));
                }
            }
            _ => {}
        }
    }
    if let Some(has_obj) = obj.get("has").and_then(Value::as_object) {
        acc = intersect_dispatch(
            acc,
            field_has_dispatch(has_obj, constraints, effective_kind),
        );
    }
    if let Some(calls) = obj.get("matches").and_then(Value::as_object)
        && let Some(member_arg) = calls
            .get("polars-member")
            .and_then(Value::as_object)
            .and_then(|args| args.get("MEMBER"))
            .and_then(Value::as_object)
            .and_then(|member| member.get("regex"))
            .and_then(Value::as_str)
            .and_then(regex_end_ident_alternatives)
    {
        acc = intersect_dispatch(
            acc,
            NodeDispatch::AttrOrFromImport {
                names: member_arg,
                module: "polars".to_owned(),
            },
        );
    }
    acc
}

fn extract_rule_dispatch<'a>(
    node: &'a Value,
    scope: RuleScope<'a>,
    inherited_kind: Option<&'a str>,
    seen: &mut BTreeSet<ActiveUtil<'a>>,
) -> NodeDispatch {
    let Some(obj) = node.as_object() else {
        return NodeDispatch::Any;
    };
    let effective_kind = obj.get("kind").and_then(Value::as_str).or(inherited_kind);
    let mut acc = extract_direct_dispatch(obj, scope.constraints, effective_kind);
    if let Some(name) = obj.get("matches").and_then(Value::as_str)
        && let Some(resolved) = scope.resolve_match(name)
        && seen.insert(resolved.key)
    {
        let sub = extract_rule_dispatch(resolved.node, resolved.scope, effective_kind, seen);
        acc = intersect_dispatch(acc, sub);
        seen.remove(&resolved.key);
    }
    if let Some(items) = obj.get("all").and_then(Value::as_array) {
        let mut all_kind = effective_kind;
        for sub in items {
            if all_kind.is_none()
                && let Some(k) = sub
                    .as_object()
                    .and_then(|m| m.get("kind"))
                    .and_then(Value::as_str)
            {
                all_kind = Some(k);
            }
        }
        for sub in items {
            let d = extract_rule_dispatch(sub, scope, all_kind, seen);
            acc = intersect_dispatch(acc, d);
        }
    }
    if let Some(items) = obj.get("any").and_then(Value::as_array)
        && !items.is_empty()
    {
        let any_dispatch = extract_any_dispatch(items, scope, effective_kind, seen);
        acc = intersect_dispatch(acc, any_dispatch);
    }
    acc
}

fn extract_any_dispatch<'a>(
    items: &'a [Value],
    scope: RuleScope<'a>,
    effective_kind: Option<&'a str>,
    seen: &mut BTreeSet<ActiveUtil<'a>>,
) -> NodeDispatch {
    let mut union = BTreeSet::new();
    let mut tag: Option<u8> = None;
    let mut module_name: Option<String> = None;
    for sub in items {
        let (branch_tag, names, branch_mod) =
            match extract_rule_dispatch(sub, scope, effective_kind, seen) {
                NodeDispatch::Call(names) => (1u8, names, None),
                NodeDispatch::Attr(names) => (2u8, names, None),
                NodeDispatch::Kwarg(names) => (3u8, names, None),
                NodeDispatch::DottedName(names) => (4u8, names, None),
                NodeDispatch::Ident(names) => (5u8, names, None),
                NodeDispatch::AttrOrFromImport { names, module } => (6u8, names, Some(module)),
                NodeDispatch::AttrParentAttr(names) => (7u8, names, None),
                NodeDispatch::CallOrAliasedFrom { names, module } => (8u8, names, Some(module)),
                NodeDispatch::AttrObjectModule(_) | NodeDispatch::Any => return NodeDispatch::Any,
            };
        if let Some(prev) = tag {
            if prev != branch_tag || module_name != branch_mod {
                return NodeDispatch::Any;
            }
        } else {
            tag = Some(branch_tag);
            module_name = branch_mod;
        }
        union.extend(names);
        if union.len() > 64 {
            return NodeDispatch::Any;
        }
    }
    if union.is_empty() {
        return NodeDispatch::Any;
    }
    let list: Vec<String> = union.into_iter().collect();
    match tag {
        Some(1) => NodeDispatch::Call(list),
        Some(2) => NodeDispatch::Attr(list),
        Some(3) => NodeDispatch::Kwarg(list),
        Some(4) => NodeDispatch::DottedName(list),
        Some(5) => NodeDispatch::Ident(list),
        Some(6) => NodeDispatch::AttrOrFromImport {
            names: list,
            module: module_name.unwrap_or_default(),
        },
        Some(7) => NodeDispatch::AttrParentAttr(list),
        Some(8) => NodeDispatch::CallOrAliasedFrom {
            names: list,
            module: module_name.unwrap_or_default(),
        },
        _ => NodeDispatch::Any,
    }
}

/// The Rust literal of the token groups of each document, as `RuleSource::doc_tokens` holds them.
pub(crate) fn doc_tokens_literal(
    documents: &[Value],
    pack_utils: &BTreeMap<String, Value>,
) -> String {
    documents
        .iter()
        .map(|doc| {
            let groups = extract_doc_groups(doc, pack_utils);
            let rendered: Vec<String> = groups
                .iter()
                .map(|group| {
                    let items: Vec<String> = group.iter().map(|tok| format!("{tok:?}")).collect();
                    format!("&[{}]", items.join(", "))
                })
                .collect();
            format!("&[{}]", rendered.join(", "))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The token groups of one rule document, resolving `matches` through its own and the pack's
/// utility rules, sorted most selective first and capped at four.
pub(crate) fn extract_doc_groups(
    doc: &Value,
    pack_utils: &BTreeMap<String, Value>,
) -> Vec<Vec<String>> {
    let Some(rule) = doc.get("rule") else {
        return Vec::new();
    };
    let scope = RuleScope::for_document(doc, pack_utils);
    let mut seen = BTreeSet::new();
    let mut groups = extract_rule_groups(rule, scope, &mut seen);
    normalize_groups(&mut groups);
    groups
}

fn normalize_groups(groups: &mut Vec<Vec<String>>) {
    for group in groups.iter_mut() {
        group.sort();
        group.dedup();
    }
    groups.retain(|g| !g.is_empty());
    groups.sort_by_key(|group| {
        let min_len = group.iter().map(String::len).min().unwrap_or(0);
        let generic = usize::from(group.len() == 1 && is_generic_token(&group[0]));
        (
            generic,
            group.len().min(8),
            usize::MAX - min_len,
            group.len(),
        )
    });
    groups.dedup();
    groups.truncate(4);
}

fn extract_rule_groups<'a>(
    node: &'a Value,
    scope: RuleScope<'a>,
    seen: &mut BTreeSet<ActiveUtil<'a>>,
) -> Vec<Vec<String>> {
    let Some(obj) = node.as_object() else {
        return Vec::new();
    };
    let mut groups: Vec<Vec<String>> = Vec::new();
    if let Some(pat) = obj.get("pattern").and_then(Value::as_str) {
        for ident in pattern_required_idents(pat) {
            groups.push(vec![ident]);
        }
        if let Some(constraints) = scope.constraints {
            for mv in single_metavars(pat) {
                if let Some(constraint) = constraints.get(mv) {
                    groups.extend(extract_rule_groups(
                        constraint,
                        scope.without_constraints(),
                        seen,
                    ));
                }
            }
        }
    }
    if let Some(rx) = obj.get("regex").and_then(Value::as_str) {
        groups.extend(regex_required_groups(rx));
    }
    for key in ["has", "inside", "precedes", "follows"] {
        if let Some(sub) = obj.get(key) {
            groups.extend(extract_rule_groups(sub, scope, seen));
        }
    }
    match obj.get("matches") {
        Some(Value::String(name)) => {
            if let Some(resolved) = scope.resolve_match(name)
                && seen.insert(resolved.key)
            {
                groups.extend(extract_rule_groups(resolved.node, resolved.scope, seen));
                seen.remove(&resolved.key);
            }
        }
        Some(Value::Object(calls)) => {
            for (name, args) in calls {
                if let Some(resolved) = scope.resolve_call(name, args)
                    && seen.insert(resolved.key)
                {
                    groups.extend(extract_rule_groups(resolved.node, resolved.scope, seen));
                    seen.remove(&resolved.key);
                }
            }
        }
        _ => {}
    }
    if let Some(items) = obj.get("all").and_then(Value::as_array) {
        for sub in items {
            groups.extend(extract_rule_groups(sub, scope, seen));
        }
    }
    if let Some(items) = obj.get("any").and_then(Value::as_array)
        && !items.is_empty()
    {
        let mut branch_groups: Vec<Vec<Vec<String>>> = Vec::with_capacity(items.len());
        let mut all_guarded = true;
        for sub in items {
            let mut sub_groups = extract_rule_groups(sub, scope, seen);
            normalize_groups(&mut sub_groups);
            if sub_groups.is_empty() {
                all_guarded = false;
                break;
            }
            branch_groups.push(sub_groups);
        }
        if all_guarded {
            if let Some(first) = branch_groups.first() {
                for shared in first {
                    if branch_groups[1..].iter().all(|b| b.contains(shared)) {
                        groups.push(shared.clone());
                    }
                }
            }
            let mut union = BTreeSet::new();
            let mut ok = true;
            for branch in &branch_groups {
                if let Some(best) = branch.first() {
                    union.extend(best.iter().cloned());
                    if union.len() > 256 {
                        ok = false;
                        break;
                    }
                }
            }
            if ok && !union.is_empty() {
                groups.push(union.into_iter().collect());
            }
        }
    }
    groups
}

fn single_metavars(pattern: &str) -> Vec<&str> {
    let bytes = pattern.as_bytes();
    let mut vars = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            let dollars = bytes[i..].iter().take_while(|&&b| b == b'$').count();
            i += dollars;
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_uppercase() || bytes[i].is_ascii_digit() || bytes[i] == b'_')
            {
                i += 1;
            }
            if dollars == 1 && i > start && bytes[start] != b'_' {
                vars.push(&pattern[start..i]);
            }
        } else {
            i += 1;
        }
    }
    vars
}

fn pattern_required_idents(pattern: &str) -> Vec<String> {
    let bytes = pattern.as_bytes();
    let mut i = 0;
    let mut found = BTreeSet::new();
    while i < bytes.len() {
        match bytes[i] {
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'\'' | b'"' => i = skip_quoted(bytes, i),
            b'$' => {
                while i < bytes.len() && bytes[i] == b'$' {
                    i += 1;
                }
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
            }
            b if b.is_ascii_alphabetic() || b == b'_' => {
                let prev_digit = i > 0 && bytes[i - 1].is_ascii_digit();
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let next_quote = matches!(bytes.get(i), Some(b'\'' | b'"'));
                if !prev_digit && !next_quote && i - start >= 2 {
                    found.insert(pattern[start..i].to_owned());
                }
            }
            _ => i += 1,
        }
    }
    found.into_iter().collect()
}

fn regex_required_groups(rx: &str) -> Vec<Vec<String>> {
    if !rx.is_ascii() || rx.contains("(?i") {
        return Vec::new();
    }
    if let Some(groups) = from_import_regex_groups(rx) {
        return groups;
    }
    let Some(body) = rx
        .strip_prefix(r"(^|\.)")
        .or_else(|| rx.strip_prefix('^'))
        .or_else(|| rx.strip_prefix(r"\b"))
    else {
        return Vec::new();
    };
    let Some(body) = body
        .strip_suffix(r"(\.|$)")
        .or_else(|| body.strip_suffix('$'))
        .or_else(|| body.strip_suffix(r"\b"))
    else {
        return Vec::new();
    };
    if let (Some(open), Some(close)) = (body.find('('), body.rfind(')'))
        && open < close
    {
        let prefix = &body[..open];
        let inner = &body[open + 1..close];
        let suffix = &body[close + 1..];
        if !inner.contains('(')
            && !inner.contains(')')
            && !prefix.contains('|')
            && !suffix.contains('|')
        {
            let inner_stripped = inner.strip_prefix("?:").unwrap_or(inner);
            let mut out = Vec::new();
            if prefix.is_empty() && suffix.is_empty() {
                if let Some(tokens) = ident_alternatives(inner_stripped) {
                    out.push(tokens);
                }
                return out;
            }
            if is_escaped_dotted(prefix) && is_escaped_dotted(suffix) {
                if prefix.ends_with(r"\.")
                    && let Some(seg) = longest_ident_segment(prefix)
                {
                    out.push(vec![seg]);
                }
                if suffix.starts_with(r"\.")
                    && let Some(seg) = longest_ident_segment(suffix)
                {
                    out.push(vec![seg]);
                }
                let mut expanded = BTreeSet::new();
                let mut all_valid = true;
                for alt in inner_stripped.split('|') {
                    let combined = format!("{prefix}{alt}{suffix}");
                    let Some(seg) = longest_ident_segment(&combined) else {
                        all_valid = false;
                        break;
                    };
                    expanded.insert(seg);
                    if expanded.len() > 256 {
                        all_valid = false;
                        break;
                    }
                }
                if all_valid && !expanded.is_empty() {
                    out.push(expanded.into_iter().collect());
                }
                return out;
            }
        }
        return Vec::new();
    }
    if body.contains('(') || body.contains(')') || body.contains('|') {
        return Vec::new();
    }
    ident_alternatives(body).into_iter().collect()
}

fn is_escaped_dotted(escaped: &str) -> bool {
    let unescaped = escaped.replace(r"\.", ".");
    unescaped
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
}

fn from_import_regex_groups(rx: &str) -> Option<Vec<Vec<String>>> {
    let rest = rx.strip_prefix(r"^from\s+")?;
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' {
            i += 1;
        } else if bytes.get(i..i + 2) == Some(br"\.") {
            i += 2;
        } else {
            break;
        }
    }
    let prefix = &rest[..i];
    let after = &rest[i..];
    let mut out = Vec::new();
    if let Some(seg) = longest_ident_segment(prefix) {
        out.push(vec![seg]);
    }
    if after.starts_with('(')
        && let Some(close) = after.find(')')
    {
        let group = after[1..close]
            .strip_prefix("?:")
            .unwrap_or(&after[1..close]);
        let tail = &after[close + 1..];
        if !group.contains('(')
            && (tail.starts_with(r"\s") || tail.starts_with(r"\b") || tail.starts_with(r"\."))
            && let Some(tokens) = ident_alternatives(group)
        {
            out.push(tokens);
            return Some(out);
        }
    }
    if (after.starts_with(r"\s") || after.starts_with(r"\b")) && !out.is_empty() {
        return Some(out);
    }
    None
}

fn ident_alternatives(group: &str) -> Option<Vec<String>> {
    let mut out = BTreeSet::new();
    for alt in group.split('|') {
        let seg = longest_ident_segment(alt)?;
        out.insert(seg);
        if out.len() > 256 {
            return None;
        }
    }
    (!out.is_empty()).then(|| out.into_iter().collect())
}

fn longest_ident_segment(escaped: &str) -> Option<String> {
    let unescaped = escaped.replace(r"\.", ".");
    if unescaped.is_empty()
        || !unescaped
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
    {
        return None;
    }
    unescaped
        .split('.')
        .filter(|seg| {
            seg.len() >= 2
                && seg
                    .as_bytes()
                    .first()
                    .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        })
        .max_by_key(|seg| seg.len())
        .map(str::to_owned)
}

#[cfg(test)]
#[path = "../tests/unit/pack_prefilter.rs"]
mod tests;
