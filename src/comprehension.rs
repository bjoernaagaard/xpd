use crate::names::FileIndex;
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
    pub(crate) fn statement(
        self,
        expr: &Node<'_>,
        source: &str,
        index: &FileIndex<'_>,
    ) -> Option<Replacement> {
        let (statement, scope, indent) = enclosing_statement(expr, source)?;
        let returned = statement.named_children().next()?;
        let assignment = (returned.kind() == "assignment").then_some(&returned);
        let value = match assignment {
            Some(assign) => assign.field("right")?,
            None => returned.clone(),
        };
        let collected = fresh_name(index, "collected");
        let mut lines = Vec::new();
        let direct = expr.range() == value.range();
        let mut replacements = Vec::new();
        if !direct {
            bind_call_arguments(
                index,
                expr,
                &value,
                &statement,
                &collected,
                &mut lines,
                &mut replacements,
            )?;
        } else if statement.kind() == "expression_statement" && assignment.is_none() {
            return None;
        }
        let text = match self {
            Self::BindArgument if !direct => {
                lines.push(format!("{collected} = {}", expr.text()));
                lines.push(replace_ranges(source, statement.range(), &replacements));
                lines.join(&format!("\n{indent}"))
            }
            Self::BindArgument => return None,
            Self::SingleLoop | Self::NestedLoop => {
                if !matches!(
                    expr.kind().as_ref(),
                    "list_comprehension" | "dictionary_comprehension"
                ) {
                    return None;
                }
                let direct_target = assignment
                    .filter(|_| direct)
                    .and_then(|assignment| accumulator_target(assignment, &statement, &scope));
                let result = direct_target
                    .as_ref()
                    .map_or_else(|| collected.clone(), |n| n.text().into_owned());
                let init = if expr.kind() == "list_comprehension" {
                    "[]"
                } else {
                    "{}"
                };
                if direct_target.is_some() {
                    lines.push(replace_ranges(
                        source,
                        statement.range(),
                        &[(expr.range(), init.to_owned())],
                    ));
                } else {
                    lines.push(format!("{result} = {init}"));
                }
                lines.extend(inline_loop(
                    index, expr, source, &scope, &result, self, indent,
                )?);
                if direct_target.is_none() {
                    if direct {
                        replacements.push((expr.range(), collected));
                    }
                    lines.push(replace_ranges(source, statement.range(), &replacements));
                }
                lines.join(&format!("\n{indent}"))
            }
        };
        Some(Replacement {
            range: statement.range(),
            text,
        })
    }
}

fn fresh_name(index: &FileIndex<'_>, base: &str) -> String {
    let mut name = base.to_owned();
    let mut suffix = 1;
    while !index.occurrences(&name).is_empty() {
        suffix += 1;
        name = format!("{base}_{suffix}");
    }
    name
}

fn replace_ranges(
    source: &str,
    range: std::ops::Range<usize>,
    edits: &[(std::ops::Range<usize>, String)],
) -> String {
    let mut text = source[range.clone()].to_owned();
    for (part, replacement) in edits.iter().rev() {
        text.replace_range(
            part.start - range.start..part.end - range.start,
            replacement,
        );
    }
    text
}

fn inline_loop(
    index: &FileIndex<'_>,
    expr: &Node<'_>,
    source: &str,
    scope: &Node<'_>,
    result: &str,
    rewrite: Rewrite,
    indent: &str,
) -> Option<Vec<String>> {
    let body = expr.field("body")?;
    if body.text().starts_with('*')
        || (expr.kind() == "dictionary_comprehension" && body.kind() != "pair")
    {
        return None;
    }
    if expr
        .dfs()
        .any(|n| n.kind() == "string" && n.text().contains('\n'))
    {
        return None;
    }
    if expr.dfs().skip(1).any(|n| {
        matches!(
            n.kind().as_ref(),
            "list_comprehension"
                | "dictionary_comprehension"
                | "generator_expression"
                | "set_comprehension"
                | "yield"
        )
    }) {
        return None;
    }
    let mut names = std::collections::BTreeMap::new();
    let mut lines = Vec::new();
    let mut loops = 0;
    for (depth, clause) in expr.named_children().skip(1).enumerate() {
        let line = match clause.kind().as_ref() {
            "for_in_clause" => {
                loops += 1;
                for_header(index, expr, &clause, scope, source, loops, &mut names)?
            }
            "if_clause" if !clause.text().contains('\n') => {
                format!("{}:", renamed(&clause, &names, source))
            }
            _ => return None,
        };
        lines.push(format!("{}{line}", "    ".repeat(depth)));
    }
    if loops == 0 || matches!(rewrite, Rewrite::SingleLoop) != (loops == 1) {
        return None;
    }
    let pad = "    ".repeat(lines.len());
    let expression = |n: &Node<'_>| {
        let text = renamed(n, &names, source);
        if text.contains('\n')
            && !matches!(
                n.kind().as_ref(),
                "call" | "tuple" | "list" | "dictionary" | "parenthesized_expression"
            )
        {
            let continuation = format!("\n{indent}{pad}    ");
            let expression = text
                .lines()
                .map(str::trim_start)
                .collect::<Vec<_>>()
                .join(&continuation);
            format!("({continuation}{expression}\n{indent}{pad})")
        } else {
            text
        }
    };
    if body.kind() == "pair" {
        let key = fresh_name(index, "item_key");
        lines.push(format!("{pad}{key} = {}", expression(&body.field("key")?)));
        lines.push(format!(
            "{pad}{result}[{key}] = {}",
            expression(&body.field("value")?)
        ));
    } else {
        let item = fresh_name(index, "item");
        lines.push(format!("{pad}{item} = {}", expression(&body)));
        lines.push(format!("{pad}{result}.append({item})"));
    }
    Some(lines)
}

fn bind_call_arguments(
    index: &FileIndex<'_>,
    expr: &Node<'_>,
    value: &Node<'_>,
    statement: &Node<'_>,
    collected: &str,
    lines: &mut Vec<String>,
    replacements: &mut Vec<(std::ops::Range<usize>, String)>,
) -> Option<()> {
    let argument = match expr.parent()? {
        keyword if keyword.kind() == "keyword_argument" => keyword,
        _ => expr.clone(),
    };
    let args = argument.parent()?;
    let call = args.parent()?;
    if args.kind() != "argument_list"
        || call.kind() != "call"
        || args.named_children().any(|arg| {
            matches!(
                arg.kind().as_ref(),
                "list_splat" | "dictionary_splat" | "comment"
            )
        })
    {
        return None;
    }
    let mut receiver = value.clone();
    while receiver.kind() == "attribute" {
        receiver = receiver.field("object")?;
    }
    if receiver.range() != call.range() {
        return None;
    }
    let callable = call.field("function")?;
    if !matches!(callable.kind().as_ref(), "identifier" | "attribute")
        || callable.text().contains(char::is_whitespace)
    {
        return None;
    }
    let target = fresh_name(index, "call_target");
    lines.push(format!("{target} = {}", callable.text()));
    replacements.push((callable.range(), target));
    for (position, earlier) in args
        .named_children()
        .take_while(|node| node.range() != argument.range())
        .enumerate()
    {
        if statement.kind() == "return_statement"
            || matches!(
                earlier.kind().as_ref(),
                "dictionary_splat" | "list_splat" | "comment"
            )
        {
            return None;
        }
        let prior = if earlier.kind() == "keyword_argument" {
            earlier.field("value")?
        } else {
            earlier
        };
        if crate::syntax::string_literal(&prior).is_some()
            || matches!(prior.kind().as_ref(), "integer" | "true" | "false" | "none")
        {
            continue;
        }
        let name = fresh_name(index, &format!("argument_{}", position + 1));
        lines.push(format!("{name} = {}", prior.text()));
        replacements.push((prior.range(), name));
    }
    if args.named_children().count() == 1 && argument.range() == expr.range() {
        replacements.push((args.range(), format!("({collected})")));
    } else {
        replacements.push((expr.range(), collected.to_owned()));
    }
    Some(())
}

fn accumulator_target<'t>(
    assignment: &Node<'t>,
    statement: &Node<'_>,
    scope: &Node<'_>,
) -> Option<Node<'t>> {
    let target = assignment.field("left")?;
    if target.kind() != "identifier"
        || statement
            .ancestors()
            .take_while(|node| node.range() != scope.range())
            .any(|node| matches!(node.kind().as_ref(), "try_statement" | "with_statement"))
    {
        return None;
    }
    let used = scope
        .dfs()
        .filter(|node| {
            node.range() != target.range()
                && crate::names::is_identifier_named(node, &target.text())
        })
        .any(|node| {
            node.range().start < statement.range().end
                || node
                    .ancestors()
                    .take_while(|parent| parent.range() != scope.range())
                    .any(|parent| {
                        matches!(
                            parent.kind().as_ref(),
                            "function_definition" | "lambda" | "generator_expression"
                        )
                    })
        });
    (!used).then_some(target)
}

fn enclosing_statement<'t, 's>(
    expr: &Node<'t>,
    source: &'s str,
) -> Option<(Node<'t>, Node<'t>, &'s str)> {
    if !matches!(
        expr.kind().as_ref(),
        "list_comprehension"
            | "set_comprehension"
            | "dictionary_comprehension"
            | "generator_expression"
    ) {
        return None;
    }
    let statement = expr.ancestors().find(|node| {
        matches!(
            node.kind().as_ref(),
            "return_statement" | "expression_statement"
        )
    })?;
    let block = statement.parent()?;
    if block.kind() != "block" {
        return None;
    }
    let scope = block.ancestors().find(|node| {
        matches!(
            node.kind().as_ref(),
            "function_definition" | "class_definition"
        )
    })?;
    if scope.kind() != "function_definition" {
        return None;
    }
    let before = &source[..statement.range().start];
    let indent = before.rsplit('\n').next()?;
    if indent.is_empty() || !indent.bytes().all(|byte| byte == b' ') {
        return None;
    }
    if expr
        .root()
        .root()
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
    if scope.dfs().any(|n| {
        n.kind() == "identifier"
            && matches!(
                n.text().as_ref(),
                "locals" | "vars" | "exec" | "eval" | "_getframe" | "currentframe"
            )
    }) {
        return None;
    }
    Some((statement, scope, indent))
}

fn renamed(
    node: &Node<'_>,
    names: &std::collections::BTreeMap<String, String>,
    source: &str,
) -> String {
    let edits = node
        .dfs()
        .filter(|n| n.kind() == "identifier")
        .filter_map(|n| {
            let replacement = names.get(n.text().as_ref())?;
            if n.parent().is_some_and(|p| {
                ["attribute", "name"]
                    .into_iter()
                    .any(|key| p.field(key).is_some_and(|attr| attr.range() == n.range()))
            }) {
                return None;
            }
            Some((n.range(), replacement.clone()))
        })
        .collect::<Vec<_>>();
    replace_ranges(source, node.range(), &edits)
}

fn for_header(
    index: &FileIndex<'_>,
    expr: &Node<'_>,
    clause: &Node<'_>,
    scope: &Node<'_>,
    source: &str,
    loops: usize,
    names: &mut std::collections::BTreeMap<String, String>,
) -> Option<String> {
    let left = clause.field("left")?;
    let right = clause.field("right")?;
    if !matches!(
        left.kind().as_ref(),
        "identifier" | "pattern_list" | "tuple_pattern"
    ) || left.dfs().filter(Node::is_named).any(|n| {
        !matches!(
            n.kind().as_ref(),
            "identifier" | "pattern_list" | "tuple_pattern"
        )
    }) {
        return None;
    }
    let mut iterable = renamed(&right, names, source);
    if iterable.contains('\n') {
        iterable = format!("({iterable})");
    }
    for name in left.dfs().filter(|n| n.kind() == "identifier") {
        let original = name.text().into_owned();
        if loops > 1
            && expr
                .named_children()
                .skip(1)
                .take_while(|prev| prev.range().start <= clause.range().start)
                .any(|prev| {
                    prev.dfs().any(|n| {
                        crate::names::is_identifier_named(&n, &original)
                            && !left.range().contains(&n.range().start)
                    })
                })
        {
            return None;
        }
        let collision = scope.dfs().any(|n| {
            crate::names::is_identifier_named(&n, &original)
                && (!expr.range().contains(&n.range().start)
                    || right.range().contains(&n.range().start))
        });
        if !collision {
            continue;
        }
        if expr.dfs().any(|n| n.kind() == "interpolation") {
            return None;
        }
        let base = match original.as_str() {
            "_" => "_unused".to_owned(),
            "collected" | "item" | "item_key" | "call_target" => {
                format!("loop_{original}")
            }
            _ if original.starts_with("argument_") => format!("loop_{original}"),
            _ => original.clone(),
        };
        let replacement = fresh_name(index, &base);
        if names.values().any(|used| used == &replacement) {
            return None;
        }
        names.insert(original, replacement);
    }
    Some(format!(
        "for {} in {iterable}:",
        renamed(&left, names, source)
    ))
}
