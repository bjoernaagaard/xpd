pub(crate) mod algebra;
mod bind;
pub(crate) mod call_edit;
pub(crate) mod files;
pub(crate) mod import_move;
mod loop_expand;
pub(crate) mod move_module;
mod multi_site;
pub(crate) mod plan;
pub(crate) mod plan_apply;
pub(crate) mod rng_migrate;
mod scope;
pub(crate) mod workspace;
use crate::names::FileIndex;
use crate::scan::Replacement;
use crate::syntax::Node;
use ast_grep_core::{NodeMatch, tree_sitter::StrDoc};
use ast_grep_language::SupportLang;
use bind::bind_call_arguments;
use loop_expand::{accumulator_target, inline_loop};
use scope::{enclosing_statement, fresh_name, replace_ranges};
use serde::Deserialize;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum StructuralFix {
    BindArgument,
    SingleLoop,
    NestedLoop,
    MultiLineArgument,
    MergeDicts,
    UnpackDict,
    FrontInsert,
    Slots,
    Deprecated,
    ArrayDefault,
    Smallest,
    Largest,
    Ranks,
}

impl StructuralFix {
    fn statement(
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
            Self::BindArgument | Self::MultiLineArgument if !direct => {
                lines.push(format!("{collected} = {}", expr.text()));
                lines.push(replace_ranges(source, statement.range(), &replacements));
                lines.join(&format!("\n{indent}"))
            }

            Self::SingleLoop | Self::NestedLoop | Self::MergeDicts => {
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
            _ => return None,
        };
        Some(Replacement {
            range: statement.range(),
            text,
        })
    }
}

pub(crate) fn build_fix(
    spec: StructuralFix,
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    if !matches!(
        spec,
        StructuralFix::BindArgument | StructuralFix::SingleLoop | StructuralFix::NestedLoop
    ) && matched
        .ancestors()
        .chain(std::iter::once((**matched).clone()))
        .filter(|node| node.kind() == "function_definition")
        .any(|node| node.children().any(|child| child.kind() == "async"))
    {
        return None;
    }
    match spec {
        StructuralFix::FrontInsert => multi_site::front_insert(matched, source),
        StructuralFix::Slots => multi_site::slots(matched, source),
        StructuralFix::Deprecated => multi_site::deprecated(matched, source),
        StructuralFix::ArrayDefault => multi_site::array_default(matched, source),
        StructuralFix::UnpackDict => loop_expand::unpack(matched, source, index),
        StructuralFix::Smallest | StructuralFix::Largest | StructuralFix::Ranks => {
            bind::sort(spec, matched, source, index)
        }
        _ => Some(vec![spec.statement(matched, source, index)?]),
    }
}
