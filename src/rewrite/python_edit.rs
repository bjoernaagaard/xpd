//! Shared Python AST inspection and source-editing primitives for structural rewriters.

use std::collections::BTreeMap;
use std::ops::Range;

use super::scope::replace_ranges;
use crate::names::{FileIndex, import_binding, is_bound, is_identifier_named, statement_around};
use crate::syntax::{Node, python_string_literal};
use crate::text_edit::Replacement;

/// Positional and keyword arguments extracted from a Python call expression.
pub(super) type SplitArgs<'t> = (Vec<Node<'t>>, Vec<(String, Node<'t>)>);

/// Sorts replacements in source order and rejects empty or overlapping edit sets.
pub(super) fn validate_edits(mut edits: Vec<Replacement>) -> Option<Vec<Replacement>> {
    if edits.is_empty() {
        return None;
    }
    edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
    if edits
        .windows(2)
        .any(|pair| pair[0].range.end > pair[1].range.start)
    {
        return None;
    }
    Some(edits)
}

/// Deduplicates identical replacements and rejects conflicting edits on the same byte range.
pub(super) fn dedup_replacements(edits: Vec<Replacement>) -> Option<Vec<Replacement>> {
    let mut map: BTreeMap<(usize, usize), String> = BTreeMap::new();
    for edit in edits {
        let key = (edit.range.start, edit.range.end);
        if let Some(existing) = map.get(&key) {
            if *existing != edit.text {
                return None;
            }
        } else {
            map.insert(key, edit.text);
        }
    }
    Some(
        map.into_iter()
            .map(|((start, end), text)| Replacement {
                range: start..end,
                text,
            })
            .collect(),
    )
}

pub(super) fn non_comment_children<'t>(node: &Node<'t>) -> Vec<Node<'t>> {
    node.named_children()
        .filter(|child| child.kind() != "comment")
        .collect()
}

fn partition_call_items<'t>(
    items: impl IntoIterator<Item = Node<'t>>,
    reject_comments: bool,
) -> Option<SplitArgs<'t>> {
    let mut positional = Vec::new();
    let mut kwargs = Vec::new();
    for item in items {
        match item.kind().as_ref() {
            "list_splat" | "dictionary_splat" => return None,
            "comment" if reject_comments => return None,
            "comment" => {}
            "keyword_argument" => {
                let name = item.field("name")?.text().into_owned();
                let value = item.field("value")?;
                kwargs.push((name, value));
            }
            _ => positional.push(item),
        }
    }
    Some((positional, kwargs))
}

/// Splits call arguments strictly, rejecting splats and inline comments inside the argument list.
pub(super) fn call_args<'t>(call: &Node<'t>) -> Option<SplitArgs<'t>> {
    partition_call_items(call.field("arguments")?.named_children(), true)
}

/// Finds a keyword argument value by name in a parsed keyword argument list.
pub(super) fn find_kw<'a, 't>(kw: &'a [(String, Node<'t>)], name: &str) -> Option<&'a Node<'t>> {
    kw.iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

/// Extracts the terminal identifier name of an `identifier` or `attribute` expression.
pub(super) fn leaf_name(node: &Node<'_>) -> Option<String> {
    match node.kind().as_ref() {
        "identifier" => Some(node.text().into_owned()),
        "attribute" => Some(node.field("attribute")?.text().into_owned()),
        _ => None,
    }
}

/// Extracts the leaf symbol name of a `call` node's callee.
pub(super) fn callee_leaf(call: &Node<'_>) -> Option<String> {
    leaf_name(&call.field("function")?)
}

/// Splits an `identifier` or `attribute` callee into `(optional receiver text, leaf name)`.
pub(super) fn split_callee(callee: &Node<'_>) -> Option<(Option<String>, String)> {
    match callee.kind().as_ref() {
        "attribute" => Some((
            Some(callee.field("object")?.text().into_owned()),
            callee.field("attribute")?.text().into_owned(),
        )),
        "identifier" => Some((None, callee.text().into_owned())),
        _ => None,
    }
}

/// Computes the byte range deleting the entire line(s) occupied by `stmt`.
pub(super) fn full_stmt_removal_range(source: &str, stmt: &Node<'_>) -> Option<Range<usize>> {
    let line_start = source[..stmt.range().start]
        .rfind('\n')
        .map_or(0, |pos| pos + 1);
    if !source[line_start..stmt.range().start]
        .bytes()
        .all(|b| matches!(b, b' ' | b'\t'))
    {
        return None;
    }
    let line_end = line_end_after(stmt, source)?;
    let end = if source.as_bytes().get(line_end) == Some(&b'\r')
        && source.as_bytes().get(line_end + 1) == Some(&b'\n')
    {
        line_end + 2
    } else if source.as_bytes().get(line_end) == Some(&b'\n') {
        line_end + 1
    } else {
        line_end
    };
    Some(line_start..end)
}

/// Deletes a contiguous slice `first..=last` of items from a delimited container such as `(...)` or `{...}`.
pub(super) fn delete_delimited_span(
    container: &Node<'_>,
    items: &[Node<'_>],
    first: usize,
    last: usize,
    source: &str,
) -> Option<Replacement> {
    let first_range = items.get(first)?.range();
    let last_range = items.get(last)?.range();
    let container_range = container.range();
    let close = container_range.end.checked_sub(1)?;
    if first == 0 && last + 1 == items.len() {
        let open = container_range.start.checked_add(1)?;
        if source[open..close].contains('#') {
            return None;
        }
        return Some(Replacement {
            range: open..close,
            text: String::new(),
        });
    }
    if let Some(next_item) = items.get(last + 1) {
        let next_start = next_item.range().start;
        if source[first_range.start..next_start].contains('#') {
            return None;
        }
        return Some(Replacement {
            range: first_range.start..next_start,
            text: String::new(),
        });
    }
    let prev_end = items.get(first.checked_sub(1)?)?.range().end;
    let between = &source[prev_end..first_range.start];
    if between.contains('#') || source[first_range.start..last_range.end].contains('#') {
        return None;
    }
    let comma = between.find(',')?;
    let tail = &source[last_range.end..close];
    let end = if let Some(trailing) = tail.find(',')
        && !tail[..trailing].contains('#')
    {
        last_range.end + trailing + 1
    } else {
        last_range.end
    };
    let start = if source[container_range].contains('\n') && tail.contains(',') {
        prev_end + comma + 1
    } else {
        prev_end + comma
    };
    Some(Replacement {
        range: start..end,
        text: String::new(),
    })
}

/// Finds the nearest earlier plain assignment `name = ...` visible before `statement` in the same scope.
pub(super) fn find_binding_in_scope<'t>(
    statement: &Node<'t>,
    name: &str,
) -> Option<(Node<'t>, Node<'t>)> {
    let mut current = statement.clone();
    loop {
        for earlier in current.prev_all() {
            if earlier.kind() == "comment" {
                continue;
            }
            if earlier.kind() == "expression_statement" {
                let matched_assign = earlier.named_children().next().filter(|assign| {
                    assign.kind() == "assignment"
                        && assign
                            .field("left")
                            .is_some_and(|left| is_identifier_named(&left, name))
                });
                if let Some(assign) = matched_assign {
                    return Some((earlier, assign));
                }
            }
            if earlier
                .dfs()
                .any(|node| is_identifier_named(&node, name) && is_bound(&node))
            {
                return None;
            }
        }
        let parent_block = current.parent()?;
        let owner = parent_block.parent()?;
        if matches!(
            owner.kind().as_ref(),
            "function_definition" | "class_definition" | "module"
        ) {
            return None;
        }
        current = statement_around(owner)?;
    }
}

fn is_attr_or_kwarg_name(ident: &Node<'_>) -> bool {
    let Some(parent) = ident.parent() else {
        return false;
    };
    match parent.kind().as_ref() {
        "attribute" => parent
            .field("attribute")
            .is_some_and(|attr| attr.node_id() == ident.node_id()),
        "keyword_argument" => parent
            .field("name")
            .is_some_and(|name| name.node_id() == ident.node_id()),
        _ => false,
    }
}

/// Checks whether `ident` stands in a non-variable position such as an attribute or keyword name.
pub(super) fn is_non_var_identifier(ident: &Node<'_>) -> bool {
    if is_attr_or_kwarg_name(ident) {
        return true;
    }
    let Some(parent) = ident.parent() else {
        return false;
    };
    parent.kind() == "dotted_name"
        && parent.parent().is_some_and(|grand| {
            matches!(
                grand.kind().as_ref(),
                "aliased_import" | "import_statement" | "import_from_statement"
            )
        })
        && !is_bound(ident)
}

/// Returns the single non-comment statement in a `block`, or `None` if zero or multiple statements exist.
pub(super) fn single_body_stmt<'t>(body: &Node<'t>) -> Option<Node<'t>> {
    let mut stmts = body.named_children().filter(|n| n.kind() != "comment");
    let first = stmts.next()?;
    if stmts.next().is_some() {
        return None;
    }
    Some(first)
}

/// Returns the end byte offset of `node`'s line when trailing text is blank or a comment.
pub(super) fn line_end_after(node: &Node<'_>, source: &str) -> Option<usize> {
    let mut after = node.range().end;
    if source
        .get(..after)
        .is_some_and(|prefix| prefix.ends_with('\n'))
    {
        after = after.saturating_sub(1);
        if source
            .get(..after)
            .is_some_and(|prefix| prefix.ends_with('\r'))
        {
            after = after.saturating_sub(1);
        }
        return Some(after);
    }
    let tail = source.get(after..)?.split('\n').next()?;
    if !tail.trim().is_empty() && !tail.trim_start().starts_with('#') {
        return None;
    }
    Some(after + tail.len())
}

/// Returns the local import binding for `target`, falling back to `fallback` if not explicitly imported.
pub(super) fn module_alias(index: &FileIndex<'_>, target: &str, fallback: &str) -> String {
    for imp in &index.import_nodes {
        for node in imp.dfs() {
            if node.kind() == "identifier"
                && is_bound(&node)
                && import_binding(&node).is_some_and(|m| m == target)
            {
                return node.text().into_owned();
            }
        }
    }
    fallback.to_owned()
}

/// Resolves the local import alias for `module_name` (for example `cvxpy` -> `"cp"`).
pub(super) fn module_import_alias(index: &FileIndex<'_>, module_name: &str) -> Option<String> {
    for node in &index.import_nodes {
        match node.kind().as_ref() {
            "aliased_import" => {
                if node
                    .parent()
                    .is_some_and(|p| p.kind() == "import_statement")
                    && node.field("name").is_some_and(|n| n.text() == module_name)
                {
                    return Some(node.field("alias")?.text().into_owned());
                }
            }
            "import_statement" => {
                for child in node.named_children() {
                    if child.kind() == "dotted_name" && child.text() == module_name {
                        return Some(module_name.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Returns whether `loop_node` contains any control-flow escape or nested scope that blocks vectorization.
pub(super) fn loop_has_control_escape(loop_node: &Node<'_>) -> bool {
    loop_node.dfs().any(|n| {
        matches!(
            n.kind().as_ref(),
            "return_statement"
                | "yield"
                | "raise_statement"
                | "try_statement"
                | "function_definition"
                | "else_clause"
                | "await"
        )
    })
}

/// Whether `node` is a value-level identifier reference to `name` (not an attribute or kwarg key).
pub(super) fn is_identifier_use(node: &Node<'_>, name: &str) -> bool {
    is_identifier_named(node, name) && !is_attr_or_kwarg_name(node)
}

/// Counts value-level identifier references to `name` under `root`.
pub(super) fn count_identifier_uses(root: &Node<'_>, name: &str) -> usize {
    root.dfs().filter(|n| is_identifier_use(n, name)).count()
}

/// Checks whether `s` is a valid ASCII Python identifier and not a reserved keyword.
pub(super) fn is_valid_py_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    !matches!(
        s,
        "False"
            | "None"
            | "True"
            | "and"
            | "as"
            | "assert"
            | "async"
            | "await"
            | "break"
            | "class"
            | "continue"
            | "def"
            | "del"
            | "elif"
            | "else"
            | "except"
            | "finally"
            | "for"
            | "from"
            | "global"
            | "if"
            | "import"
            | "in"
            | "is"
            | "lambda"
            | "nonlocal"
            | "not"
            | "or"
            | "pass"
            | "raise"
            | "return"
            | "try"
            | "while"
            | "with"
            | "yield"
    )
}

/// Replaces every value-level identifier occurrence of `from` in `node` with `to`.
pub(super) fn substitute_identifier(node: &Node<'_>, source: &str, from: &str, to: &str) -> String {
    let mut edits: Vec<(Range<usize>, String)> = node
        .dfs()
        .filter(|n| is_identifier_use(n, from))
        .map(|n| (n.range(), to.to_owned()))
        .collect();
    edits.sort_by_key(|(r, _)| (r.start, r.end));
    replace_ranges(source, node.range(), &edits)
}

/// Rewrites a string literal's file extension when it ends with one of `exts`.
pub(super) fn replace_literal_ext(node: &Node<'_>, exts: &[&str], new_ext: &str) -> Option<String> {
    let raw = python_string_literal(node)?;
    for ext in exts {
        if let Some(stem) = raw.strip_suffix(ext) {
            let full = node.text();
            let quote = full.chars().next()?;
            return Some(format!("{quote}{stem}{new_ext}{quote}"));
        }
    }
    None
}

/// Formats trailing positional and keyword arguments prefixed with `", "` when non-empty.
pub(super) fn format_pos_and_kwargs(pos: &[Node<'_>], kw: &[(String, Node<'_>)]) -> String {
    let mut parts: Vec<String> = pos.iter().map(|n| n.text().into_owned()).collect();
    parts.extend(kw.iter().map(|(k, v)| format!("{k}={}", v.text())));
    if parts.is_empty() {
        String::new()
    } else {
        format!(", {}", parts.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::parse;

    fn apply_edits(source: &str, edits: Vec<Replacement>) -> String {
        let sorted = validate_edits(edits).expect("valid non-overlapping edits");
        let refs: Vec<&Replacement> = sorted.iter().collect();
        crate::text_edit::splice(source, &refs)
    }

    fn find_stmt_by_text<'t>(root: &'t crate::syntax::Root, text: &str) -> Node<'t> {
        root.root()
            .dfs()
            .find(|n| {
                matches!(n.kind().as_ref(), "expression_statement" | "for_statement")
                    && n.text() == text
            })
            .unwrap_or_else(|| panic!("statement not found: {text}"))
    }

    #[test]
    fn full_stmt_removal_range_handles_own_line_and_rejects_same_line_neighbors() {
        let own_line = "def f():\n    a = 1  # keep\n    b = 2\n";
        let root = parse(own_line);
        let stmt = find_stmt_by_text(&root, "a = 1");
        let range = full_stmt_removal_range(own_line, &stmt).expect("own line removable");
        let mut after = own_line.to_owned();
        after.replace_range(range, "");
        assert_eq!(after, "def f():\n    b = 2\n");

        let crlf = "def f():\r\n    a = 1\r\n    b = 2\r\n";
        let root = parse(crlf);
        let stmt = find_stmt_by_text(&root, "a = 1");
        let range = full_stmt_removal_range(crlf, &stmt).expect("crlf line removable");
        let mut after = crlf.to_owned();
        after.replace_range(range, "");
        assert_eq!(after, "def f():\r\n    b = 2\r\n");

        let before_neighbor =
            "def f():\n    total += 1; rng = np.random.default_rng()\n    return rng\n";
        let root = parse(before_neighbor);
        let stmt = find_stmt_by_text(&root, "rng = np.random.default_rng()");
        assert_eq!(full_stmt_removal_range(before_neighbor, &stmt), None);

        let after_neighbor =
            "def f():\n    rng = np.random.default_rng(); total += 1\n    return rng\n";
        let root = parse(after_neighbor);
        let stmt = find_stmt_by_text(&root, "rng = np.random.default_rng()");
        assert_eq!(full_stmt_removal_range(after_neighbor, &stmt), None);

        let trailing_semi = "def f():\n    a = 1;\n    b = 2\n";
        let root = parse(trailing_semi);
        let stmt = find_stmt_by_text(&root, "a = 1");
        assert_eq!(full_stmt_removal_range(trailing_semi, &stmt), None);

        let multiline_before = "def f():\n    x = 1; a = (\n        2\n    )\n    return a\n";
        let root = parse(multiline_before);
        let stmt = find_stmt_by_text(&root, "a = (\n        2\n    )");
        assert_eq!(full_stmt_removal_range(multiline_before, &stmt), None);

        let multiline_after = "def f():\n    a = (\n        2\n    ); y = 3\n    return a\n";
        let root = parse(multiline_after);
        let stmt = find_stmt_by_text(&root, "a = (\n        2\n    )");
        assert_eq!(full_stmt_removal_range(multiline_after, &stmt), None);
    }

    #[test]
    fn pandas_assign_echo_keywords_preserves_same_line_neighbors() {
        let with_before = "import pandas as pd\ndef f(df, x):\n    x = 1; a = x + 1\n    b = x + 2\n    c = x + 3\n    return df.assign(a=a, b=b, c=c)\n";
        let root = parse(with_before);
        let call = root
            .root()
            .find("df.assign(a=a, b=b, c=c)")
            .expect("assign match");
        assert!(
            super::super::pandas_fixes::pandas_assign_echo_keywords(&call, with_before).is_none()
        );

        let shared_pair = "import pandas as pd\ndef f(df, x):\n    a = x + 1; b = x + 2\n    c = x + 3\n    return df.assign(a=a, b=b, c=c)\n";
        let root = parse(shared_pair);
        let call = root
            .root()
            .find("df.assign(a=a, b=b, c=c)")
            .expect("assign match");
        assert!(
            super::super::pandas_fixes::pandas_assign_echo_keywords(&call, shared_pair).is_none()
        );

        let with_after = "import pandas as pd\ndef f(df, x):\n    a = x + 1; y = 2\n    b = x + 2\n    c = x + 3\n    return df.assign(a=a, b=b, c=c)\n";
        let root = parse(with_after);
        let call = root
            .root()
            .find("df.assign(a=a, b=b, c=c)")
            .expect("assign match");
        let edits = super::super::pandas_fixes::pandas_assign_echo_keywords(&call, with_after)
            .expect("unrelated trailing stmt keeps a untouched");
        let rewritten = apply_edits(with_after, edits);
        assert_eq!(
            rewritten,
            "import pandas as pd\ndef f(df, x):\n    a = x + 1; y = 2\n    return df.assign(a=a, b=x + 2, c=x + 3)\n"
        );

        let own_line = "import pandas as pd\ndef f(df, x):\n    a = x + 1\n    b = x + 2\n    c = x + 3\n    return df.assign(a=a, b=b, c=c)\n";
        let root = parse(own_line);
        let call = root
            .root()
            .find("df.assign(a=a, b=b, c=c)")
            .expect("assign match");
        let edits = super::super::pandas_fixes::pandas_assign_echo_keywords(&call, own_line)
            .expect("own-line assign inline");
        let rewritten = apply_edits(own_line, edits);
        assert_eq!(
            rewritten,
            "import pandas as pd\ndef f(df, x):\n    return df.assign(a=x + 1, b=x + 2, c=x + 3)\n"
        );
    }

    #[test]
    fn pandas_column_loop_to_long_preserves_same_line_neighbors() {
        let with_before = "import pandas as pd\ndef f(df):\n    x = 1; parts = []\n    for c in ['a', 'b']:\n        parts.append(pd.DataFrame({'col': c, 'val': df[c]}))\n    return pd.concat(parts, ignore_index=True)\n";
        let root = parse(with_before);
        let loop_match = root
            .root()
            .find("for c in ['a', 'b']:\n        parts.append(pd.DataFrame({'col': c, 'val': df[c]}))")
            .expect("loop match");
        assert!(
            super::super::pandas_fixes::pandas_column_loop_to_long(&loop_match, with_before)
                .is_none()
        );

        let comp_same_line_after = "import pandas as pd\ndef f(df):\n    parts = [pd.DataFrame({'col': c, 'val': df[c]}) for c in ['a', 'b']]; out = pd.concat(parts, ignore_index=True)\n    return out\n";
        let root = parse(comp_same_line_after);
        let comp_match = root
            .root()
            .find("[pd.DataFrame({'col': c, 'val': df[c]}) for c in ['a', 'b']]")
            .expect("comp match");
        assert!(
            super::super::pandas_fixes::pandas_column_loop_to_long(
                &comp_match,
                comp_same_line_after
            )
            .is_none()
        );
    }

    #[test]
    fn call_args_preserves_comment_and_generator_policies() {
        let commented = "f(\n    a,\n    # note\n    b=1,\n)\n";
        let root = parse(commented);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call")
            .expect("call node");
        assert!(call_args(&call).is_none());

        let generator_call = "sum(x for x in xs)\n";
        let root = parse(generator_call);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call")
            .expect("call node");
        assert!(call_args(&call).is_some());
    }

    #[test]
    fn identifier_role_helpers_keep_dotted_import_distinction() {
        let src = "import pkg.foo as bar\nx = obj.foo + f(foo=foo)\n";
        let root = parse(src);
        let foos: Vec<Node<'_>> = root
            .root()
            .dfs()
            .filter(|n| n.kind() == "identifier" && n.text() == "foo")
            .collect();
        assert_eq!(foos.len(), 4);
        assert!(is_non_var_identifier(&foos[0]));
        assert!(is_identifier_use(&foos[0], "foo"));
        assert!(is_non_var_identifier(&foos[1]));
        assert!(!is_identifier_use(&foos[1], "foo"));
        assert!(is_non_var_identifier(&foos[2]));
        assert!(!is_identifier_use(&foos[2], "foo"));
        assert!(!is_non_var_identifier(&foos[3]));
        assert!(is_identifier_use(&foos[3], "foo"));
    }
}
