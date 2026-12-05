//! Prefilter tokens of rule documents, shared by build.rs and `xpd author`.
//!
//! A rule document runs on a file only when, for every token group extracted from its `rule`,
//! the file text contains at least one token of the group. A document with no groups runs on
//! every file, and a group of one generic token such as `df` or `in` filters almost nothing.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

/// The Rust literal of the token groups of each document, as `RuleSource::doc_tokens` holds them.
pub fn doc_tokens_literal(documents: &[Value], pack_utils: &BTreeMap<String, Value>) -> String {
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
pub fn extract_doc_groups(doc: &Value, pack_utils: &BTreeMap<String, Value>) -> Vec<Vec<String>> {
    let Some(rule) = doc.get("rule") else {
        return Vec::new();
    };
    let own_utils = doc.get("utils").and_then(Value::as_object);
    let constraints = doc.get("constraints").and_then(Value::as_object);
    let mut seen = BTreeSet::new();
    let mut groups = extract_rule_groups(rule, own_utils, pack_utils, constraints, &mut seen);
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

/// Whether a token occurs in nearly every Python file, so a group of only it filters nothing.
pub fn is_generic_token(token: &str) -> bool {
    is_keyword_token(token)
        || matches!(
            token,
            "self"
                | "df"
                | "np"
                | "pd"
                | "plt"
                | "fig"
                | "ax"
                | "fit"
                | "get"
                | "set"
                | "len"
                | "str"
                | "int"
                | "list"
                | "dict"
                | "range"
        )
}

/// Whether a token is a Python keyword or constant, which the source of nearly any rule
/// document contains, so a document whose tokens are all keywords runs on every file.
pub fn is_keyword_token(token: &str) -> bool {
    matches!(
        token,
        "in" | "is"
            | "or"
            | "as"
            | "if"
            | "for"
            | "not"
            | "and"
            | "def"
            | "from"
            | "import"
            | "return"
            | "with"
            | "True"
            | "False"
            | "None"
    )
}

fn extract_rule_groups<'a>(
    node: &'a Value,
    own_utils: Option<&'a serde_json::Map<String, Value>>,
    pack_utils: &'a BTreeMap<String, Value>,
    constraints: Option<&'a serde_json::Map<String, Value>>,
    seen: &mut BTreeSet<&'a str>,
) -> Vec<Vec<String>> {
    let Some(obj) = node.as_object() else {
        return Vec::new();
    };
    let mut groups: Vec<Vec<String>> = Vec::new();
    if let Some(pat) = obj.get("pattern").and_then(Value::as_str) {
        for ident in pattern_required_idents(pat) {
            groups.push(vec![ident]);
        }
        if let Some(constraints) = constraints {
            for mv in single_metavars(pat) {
                if let Some(constraint) = constraints.get(mv) {
                    groups.extend(extract_rule_groups(
                        constraint, own_utils, pack_utils, None, seen,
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
            groups.extend(extract_rule_groups(
                sub,
                own_utils,
                pack_utils,
                constraints,
                seen,
            ));
        }
    }
    if let Some(name) = obj.get("matches").and_then(Value::as_str)
        && seen.insert(name)
    {
        let util = own_utils
            .and_then(|map| map.get(name))
            .or_else(|| pack_utils.get(name));
        if let Some(util) = util {
            groups.extend(extract_rule_groups(
                util,
                own_utils,
                pack_utils,
                constraints,
                seen,
            ));
        }
        seen.remove(name);
    }
    if let Some(items) = obj.get("all").and_then(Value::as_array) {
        for sub in items {
            groups.extend(extract_rule_groups(
                sub,
                own_utils,
                pack_utils,
                constraints,
                seen,
            ));
        }
    }
    if let Some(items) = obj.get("any").and_then(Value::as_array)
        && !items.is_empty()
    {
        let mut branch_groups: Vec<Vec<Vec<String>>> = Vec::with_capacity(items.len());
        let mut all_guarded = true;
        for sub in items {
            let mut sub_groups = extract_rule_groups(sub, own_utils, pack_utils, constraints, seen);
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
            b'\'' | b'"' => {
                let quote = bytes[i];
                let triple = bytes.get(i..i + 3) == Some(&[quote, quote, quote]);
                i += if triple { 3 } else { 1 };
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(bytes.len());
                    } else if triple {
                        if bytes.get(i..i + 3) == Some(&[quote, quote, quote]) {
                            i += 3;
                            break;
                        }
                        i += 1;
                    } else if bytes[i] == quote {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
            }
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
