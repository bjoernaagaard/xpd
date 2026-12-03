use crate::scan::Replacement;
use crate::syntax::Node;
use serde::Deserialize;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Rewrite {
    BindArgument,
    SingleLoop,
    NestedLoop,
}

impl Rewrite {
    pub(crate) fn statement(self, expr: &Node<'_>, source: &str) -> Option<Replacement> {
        if !matches!(
            expr.kind().as_ref(),
            "list_comprehension"
                | "set_comprehension"
                | "dictionary_comprehension"
                | "generator_expression"
        ) {
            return None;
        }
        let statement = expr
            .ancestors()
            .find(|node| node.kind() == "return_statement")?;
        let block = statement.parent()?;
        if block.kind() != "block" || block.parent()?.kind() != "function_definition" {
            return None;
        }
        let before = &source[..statement.range().start];
        let indent = before.rsplit('\n').next()?;
        if indent.is_empty() || !indent.bytes().all(|byte| byte == b' ') {
            return None;
        }
        let root = expr.root().root();
        if root
            .dfs()
            .any(|node| node.kind() == "identifier" && !node.text().is_ascii())
        {
            return None;
        }
        if expr.dfs().any(|node| {
            matches!(
                node.kind().as_ref(),
                "lambda" | "named_expression" | "comment" | "async" | "await"
            )
        }) {
            return None;
        }
        let returned = statement.named_children().next()?;
        let text = match self {
            Self::BindArgument => {
                let arguments = expr.parent()?;
                if returned.kind() != "call"
                    || returned.field("arguments")?.range() != arguments.range()
                    || arguments.named_children().next()?.range() != expr.range()
                    || expr.text().contains('\n')
                {
                    return None;
                }
                let callable = returned.field("function")?;
                if !matches!(callable.kind().as_ref(), "identifier" | "attribute")
                    || callable.text().contains(char::is_whitespace)
                {
                    return None;
                }
                let target = fresh_name(expr, "call_target");
                let collected = fresh_name(expr, "collected");
                let tail = &source[expr.range().end..returned.range().end];
                let prefix = &source[callable.range().end..expr.range().start];
                format!(
                    "{target} = {}\n{indent}{collected} = {}\n{indent}return {target}{prefix}{collected}{tail}",
                    callable.text(),
                    expr.text()
                )
            }
            Self::SingleLoop | Self::NestedLoop => {
                if returned.range() != expr.range() || expr.kind() != "list_comprehension" {
                    return None;
                }
                loop_statement(expr, indent, self)?
            }
        };
        Some(Replacement {
            range: statement.range(),
            text,
        })
    }
}

fn observes_frame(node: &Node<'_>) -> bool {
    node.dfs().any(|child| {
        matches!(
            child.kind().as_ref(),
            "call"
                | "generator_expression"
                | "list_comprehension"
                | "set_comprehension"
                | "dictionary_comprehension"
        )
    })
}

fn loop_statement(expr: &Node<'_>, indent: &str, rewrite: Rewrite) -> Option<String> {
    let body = expr.field("body")?;
    let mut clauses = expr.named_children().skip(1);
    let first = clauses.next()?;
    let outer = first.field("right")?;
    let target = first.field("left")?;
    if !matches!(
        body.kind().as_ref(),
        "identifier" | "attribute" | "subscript" | "binary_operator"
    ) || target.kind() != "identifier"
        || outer.text().contains('\n')
        || body.text().contains('\n')
    {
        return None;
    }
    let collected = fresh_name(expr, "collected");
    let helper = fresh_name(expr, "collect_items");
    let append = fresh_name(expr, "append_item");
    let iterable = fresh_name(expr, "iterable");
    let mut lines = vec![
        format!("{iterable} = {}", outer.text()),
        format!("{collected} = []"),
        format!("{append} = {collected}.append"),
        String::new(),
        format!("def {helper}() -> None:"),
        format!("    for {} in {iterable}:", target.text()),
    ];
    let mut depth = 2;
    let mut loops = 1;
    for clause in clauses {
        match clause.kind().as_ref() {
            "for_in_clause" if clause.field("left")?.kind() == "identifier" => loops += 1,
            "if_clause" => (),
            _ => return None,
        }
        if clause.text().contains('\n') || observes_frame(&clause) {
            return None;
        }
        lines.push(format!("{}{}:", "    ".repeat(depth), clause.text()));
        depth += 1;
    }
    if observes_frame(&body) || matches!(rewrite, Rewrite::SingleLoop) != (loops == 1) {
        return None;
    }
    lines.push(format!("{}{append}({})", "    ".repeat(depth), body.text()));
    lines.extend([
        String::new(),
        format!("{helper}()"),
        format!("return {collected}"),
    ]);
    Some(
        lines
            .join(&format!("\n{indent}"))
            .replace(&format!("\n{indent}\n"), "\n\n"),
    )
}

fn fresh_name(expr: &Node<'_>, base: &str) -> String {
    let root = expr.root().root();
    let mut name = base.to_owned();
    let mut suffix = 1;
    while root
        .dfs()
        .any(|node| crate::names::is_identifier_named(&node, &name))
    {
        suffix += 1;
        name = format!("{base}_{suffix}");
    }
    name
}
