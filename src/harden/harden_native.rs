//! Reliability evidence from Go and Rust source.

use std::ops::Range;
use std::path::Path;

use ast_grep_language::SupportLang;

use crate::native_code;
use crate::syntax::{Node, Root};

use super::Kind;

pub(super) fn findings(
    root: &Root,
    path: &Path,
    language: SupportLang,
) -> Vec<(Kind, usize, String)> {
    let module = root.root();
    let time = native_code::go_import_alias(&module, "time");
    let testing = native_code::go_import_alias(&module, "testing");
    let rust_imports = if language == SupportLang::Rust {
        rust_sleep_imports(&module)
    } else {
        Vec::new()
    };
    module
        .dfs()
        .filter_map(|node| {
            let (kind, evidence) = match language {
                SupportLang::Go => go_finding(&node, path, time.as_deref(), testing.as_deref()),
                SupportLang::Rust => rust_finding(&node, &rust_imports),
                _ => None,
            }?;
            Some((kind, node.start_pos().line() + 1, evidence))
        })
        .collect()
}

fn go_finding(
    node: &Node<'_>,
    path: &Path,
    time: Option<&str>,
    testing: Option<&str>,
) -> Option<(Kind, String)> {
    if node.kind() == "if_statement" {
        let condition = node.field("condition")?;
        let body = node.field("consequence")?;
        if condition.kind() == "binary_expression"
            && condition.field("operator")?.text() == "!="
            && empty_block(&body)
        {
            let left = condition.field("left")?;
            let right = condition.field("right")?;
            let (left, right) = (left.text(), right.text());
            let error = |name: &str| matches!(name, "err" | "error");
            if !(left == "nil" && error(&right) || right == "nil" && error(&left)) {
                return None;
            }
            return Some((
                Kind::SwallowedException,
                format!(
                    "An empty branch ignores the error in `{}`.",
                    condition.text()
                ),
            ));
        }
        return None;
    }
    if node.kind() != "call_expression" {
        return None;
    }
    let function = node.field("function")?;
    let receiver = function.field("operand")?;
    let method = function.field("field")?;
    let receiver = receiver.text();
    let method = method.text();
    if Some(receiver.as_ref()) == time && method == "Sleep" {
        let delay = node.field("arguments")?.named_children().next()?;
        if fixed_go_delay(&delay, receiver.as_ref()) {
            return Some((
                Kind::SleepOrRetry,
                format!("The time.Sleep call waits a fixed `{}`.", delay.text()),
            ));
        }
    }
    if native_code::is_go_test(path)
        && matches!(method.as_ref(), "Skip" | "Skipf" | "SkipNow")
        && let Some(testing) = testing
        && let Some(scope) = node.ancestors().find(native_code::go_function)
        && scope
            .field("parameters")?
            .named_children()
            .any(|parameter| {
                parameter
                    .field_children("name")
                    .any(|name| name.text() == receiver)
                    && parameter.field("type").is_some_and(|ty| {
                        let ty = ty.text();
                        ["T", "B", "F"]
                            .iter()
                            .any(|kind| ty == format!("*{testing}.{kind}"))
                    })
            })
    {
        return Some((
            Kind::DisabledTest,
            format!("The test calls `{receiver}.{method}` to skip execution."),
        ));
    }
    None
}

fn fixed_go_delay(node: &Node<'_>, time: &str) -> bool {
    match node.kind().as_ref() {
        "int_literal" => true,
        "selector_expression" => {
            node.field("operand")
                .is_some_and(|base| base.text() == time)
                && node.field("field").is_some_and(|unit| {
                    matches!(
                        unit.text().as_ref(),
                        "Nanosecond" | "Microsecond" | "Millisecond" | "Second" | "Minute" | "Hour"
                    )
                })
        }
        "binary_expression" => ["left", "right"].iter().all(|field| {
            node.field(field)
                .is_some_and(|part| fixed_go_delay(&part, time))
        }),
        "parenthesized_expression" => node
            .named_children()
            .next()
            .is_some_and(|part| fixed_go_delay(&part, time)),
        _ => false,
    }
}

fn rust_finding(node: &Node<'_>, sleep_imports: &[RustSleepImport]) -> Option<(Kind, String)> {
    match node.kind().as_ref() {
        "function_item"
            if native_code::rust_has_attribute(node, "ignore")
                && ["test", "tokio::test", "async_std::test"]
                    .iter()
                    .any(|attribute| native_code::rust_has_attribute(node, attribute)) =>
        {
            let name = node.field("name")?;
            Some((
                Kind::DisabledTest,
                format!("The test `{}` is marked `#[ignore]`.", name.text()),
            ))
        }
        "if_expression" => {
            let condition = node.field("condition")?;
            let pattern = condition.field("pattern")?;
            let body = node.field("consequence")?;
            if condition.kind() == "let_condition"
                && pattern.kind() == "tuple_struct_pattern"
                && pattern.field("type").is_some_and(|ty| ty.text() == "Err")
                && empty_block(&body)
            {
                return Some((
                    Kind::SwallowedException,
                    "An empty if-let Err branch discards the error.".to_owned(),
                ));
            }
            None
        }
        "call_expression" => rust_sleep(node, sleep_imports),
        _ => None,
    }
}

fn empty_block(node: &Node<'_>) -> bool {
    node.named_children()
        .all(|child| match child.kind().as_ref() {
            "line_comment" | "block_comment" | "comment" => true,
            "statement_list" => child.named_children().all(|item| item.kind() == "comment"),
            _ => false,
        })
}

fn rust_sleep(node: &Node<'_>, sleep_imports: &[RustSleepImport]) -> Option<(Kind, String)> {
    let function = node.field("function")?;
    let called = function.text();
    let called = called.trim_start_matches("::");
    let is_awaited = node
        .parent()
        .is_some_and(|parent| parent.kind() == "await_expression");
    let fixed_sleep = called == "std::thread::sleep"
        || called == "tokio::time::sleep" && is_awaited
        || sleep_imports.iter().any(|import| {
            import.call == called
                && import.scope.contains(&node.range().start)
                && (!import.requires_await || is_awaited)
        });
    if !fixed_sleep {
        return None;
    }
    let delay = node.field("arguments")?.named_children().next()?;
    let constructor = delay.field("function")?;
    let constructor = constructor.text();
    let (duration, method) = constructor.rsplit_once("::")?;
    if !matches!(
        duration,
        "Duration" | "std::time::Duration" | "core::time::Duration" | "tokio::time::Duration"
    ) || !matches!(
        method,
        "new"
            | "from_secs"
            | "from_millis"
            | "from_micros"
            | "from_nanos"
            | "from_secs_f32"
            | "from_secs_f64"
    ) || !delay
        .field("arguments")?
        .named_children()
        .filter(|arg| !matches!(arg.kind().as_ref(), "line_comment" | "block_comment"))
        .all(|arg| matches!(arg.kind().as_ref(), "integer_literal" | "float_literal"))
    {
        return None;
    }
    Some((
        Kind::SleepOrRetry,
        format!("The sleep call waits a fixed `{}`.", delay.text()),
    ))
}

struct RustSleepImport {
    call: String,
    scope: Range<usize>,
    requires_await: bool,
}

fn rust_sleep_imports(module: &Node<'_>) -> Vec<RustSleepImport> {
    let mut imports = Vec::new();
    for declaration in module.dfs().filter(|node| node.kind() == "use_declaration") {
        let (Some(arg), Some(scope)) = (declaration.field("argument"), declaration.parent()) else {
            continue;
        };
        native_code::rust_use_bindings(&arg, "", &mut |path, alias| {
            let call = match path {
                "std::thread" | "tokio::time" => format!("{alias}::sleep"),
                "std::thread::sleep" | "tokio::time::sleep" => alias.to_owned(),
                _ => return false,
            };
            imports.push(RustSleepImport {
                call,
                scope: scope.range(),
                requires_await: path.starts_with("tokio::"),
            });
            false
        });
    }
    imports
}
