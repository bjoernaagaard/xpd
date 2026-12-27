//! The fix of `untangle/private-import-reexport`: the import of the same objects from the package
//! that exports them.

use std::collections::HashMap;

use serde::Deserialize;
use xpd_fix::edit::line_indent;
use xpd_python::{PyNode, SynField, SynKind};

use super::{TextEdit, nodes_on_line, rest_of_line, starts_line};

/// A proven public path and the local binding that must survive the move.
#[derive(Deserialize)]
struct Promotion {
    name: String,
    bound: String,
    package: String,
    public: String,
}

/// The edit for the `from` import that starts on `line`. `encoded` is the JSON list of promotions
/// that the finding carries.
pub fn reexport_rewrite(root: PyNode<'_>, line: usize, encoded: &str) -> Option<TextEdit> {
    let statement =
        nodes_on_line(root, line).find(|node| node.kind() == SynKind::ImportFromStatement)?;
    Some((
        statement.range(),
        reexport_rewrite_node(statement, encoded)?,
    ))
}

/// The code that replaces the import `stmt`. Names that share one package keep their layout and
/// the comments between them. Otherwise each name gets a statement of its own in the block of
/// `stmt`, and each comment a line. `None` when `encoded` does not fit the statement, or when a
/// comment would hide code that shares a line with it.
pub fn reexport_rewrite_node(stmt: PyNode<'_>, encoded: &str) -> Option<String> {
    let promotions: Vec<Promotion> = serde_json::from_str(encoded).ok()?;
    let module = stmt.field(SynField::ModuleName)?;
    let mut imports = Vec::new();
    let mut pending: HashMap<_, _> = promotions.iter().map(|p| (p.name.as_str(), p)).collect();
    for item in stmt.field_children(SynField::Name) {
        let name = item.field(SynField::Name).unwrap_or(item);
        let bound = item.field(SynField::Alias).unwrap_or(name);
        if let Some(p) = pending.remove(name.text()) {
            if p.bound != bound.text() {
                return None;
            }
            let replacement = if p.public == p.name {
                item.text().to_owned()
            } else if p.public == p.bound {
                p.public.clone()
            } else {
                format!("{} as {}", p.public, p.bound)
            };
            imports.push((item, p.package.as_str(), replacement));
        } else {
            imports.push((item, module.text(), item.text().to_owned()));
        }
    }
    if promotions.is_empty() || !pending.is_empty() {
        return None;
    }
    let package = imports.first()?.1;
    if imports.iter().all(|(_, path, _)| *path == package) {
        let start = stmt.range().start;
        let mut text = stmt.text().to_owned();
        for (item, _, replacement) in imports.iter().rev() {
            let range = item.range();
            text.replace_range(range.start - start..range.end - start, replacement);
        }
        let range = module.range();
        text.replace_range(range.start - start..range.end - start, package);
        return Some(text);
    }
    let mut lines = Vec::new();
    let mut comments = stmt
        .dfs()
        .filter(|node| node.kind() == SynKind::Comment)
        .peekable();
    let has_comments = comments.peek().is_some();
    for (item, path, binding) in imports {
        while let Some(comment) = comments.next_if(|node| node.range().start < item.range().start) {
            lines.push(comment.text().trim_end().to_owned());
        }
        lines.push(format!("from {path} import {binding}"));
    }
    lines.extend(comments.map(|node| node.text().trim_end().to_owned()));
    if has_comments && (!starts_line(stmt) || rest_of_line(stmt).starts_with(';')) {
        return None;
    }
    let separator = if starts_line(stmt) {
        format!("\n{}", line_indent(stmt.source(), stmt.range().start))
    } else {
        "; ".to_owned()
    };
    Some(lines.join(&separator))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tests::fixed;

    const HELPER: &str =
        r#"[{"name": "helper", "bound": "helper", "package": "lib", "public": "helper"}]"#;

    fn rewritten(source: &str, line: usize, encoded: &str) -> Option<String> {
        fixed(source, |root| {
            Some(vec![reexport_rewrite(root, line, encoded)?])
        })
    }

    #[test]
    fn split_imports_stay_in_their_block() {
        for (source, line, result) in [
            (
                "if ENABLED:\n    from lib._internal import helper, extra\n",
                2,
                Some(
                    "if ENABLED:\n    from lib import helper\n    from lib._internal import extra\n",
                ),
            ),
            (
                "from lib._internal import helper, extra\n",
                1,
                Some("from lib import helper\nfrom lib._internal import extra\n"),
            ),
            (
                "def f():\n\tif x:\n\t\tfrom lib._internal import helper, extra as e\n\t\treturn e\n",
                3,
                Some(
                    "def f():\n\tif x:\n\t\tfrom lib import helper\n\t\tfrom lib._internal import extra as e\n\t\treturn e\n",
                ),
            ),
            (
                "if x: from lib._internal import helper, extra\n",
                1,
                Some("if x: from lib import helper; from lib._internal import extra\n"),
            ),
            (
                "if x:\n    from lib._internal import (\n        # first\n        helper,  # one\n        extra,  # two\n    )  # end\n",
                2,
                Some(
                    "if x:\n    # first\n    from lib import helper\n    # one\n    from lib._internal import extra\n    # two  # end\n",
                ),
            ),
            (
                "if x: from lib._internal import (helper,  # one\n    extra)\n",
                1,
                None,
            ),
            (
                "from lib._internal import (helper,\n    extra  # one\n); y = 1\n",
                1,
                None,
            ),
        ] {
            let found = rewritten(source, line, HELPER);
            assert_eq!(found.as_deref(), result, "{source}");
        }
    }

    #[test]
    fn names_of_one_package_keep_their_layout() {
        let source = "from lib._internal import (\n    _run as run,  # note\n)\n";
        let encoded = r#"[{"name": "_run", "bound": "run", "package": "lib", "public": "run"}]"#;
        assert_eq!(
            rewritten(source, 1, encoded).as_deref(),
            Some("from lib import (\n    run,  # note\n)\n")
        );
        let renamed =
            r#"[{"name": "_run", "bound": "run", "package": "lib", "public": "execute"}]"#;
        assert_eq!(
            rewritten(source, 1, renamed).as_deref(),
            Some("from lib import (\n    execute as run,  # note\n)\n")
        );
    }

    #[test]
    fn a_finding_that_does_not_fit_is_refused() {
        let source = "from lib._internal import helper as other\n";
        for encoded in [HELPER, "[]", "nonsense"] {
            assert_eq!(rewritten(source, 1, encoded), None, "{encoded}");
        }
        assert_eq!(rewritten("import lib\n", 1, HELPER), None);
        let missing = "from lib._internal import extra\n";
        assert_eq!(rewritten(missing, 1, HELPER), None);
    }
}
