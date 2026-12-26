//! The questions, the evidence and the likely answers of each kind of plan.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use xpd_python::query::{call_receiver, code_children, python_string_literal};
use xpd_python::{PyNode, SynField, SynKind};

use super::evidence::{
    calls_method, is_typed_parameter, likely_names, parameter_name, refactor_target,
    replace_target, top_level_statement,
};
use super::{ChainMethodMode, FixPlan, FixPlanSpec, HoleSpec, ReplaceTarget, RewriteTargetMode};
use crate::build::call_around;
use crate::rewrite::LegacyRandom;

const EXPRESSION: &str = "python-expr";

fn expression(name: &str, default: &str) -> HoleSpec {
    HoleSpec::new(name, EXPRESSION).or(default)
}

fn choice(name: &str, choices: &[&str], default: &str) -> HoleSpec {
    HoleSpec::choice(name, choices.iter().map(|choice| (*choice).to_owned())).or(default)
}

/// One answer that gives every hole its default.
fn defaults(holes: &[HoleSpec]) -> Vec<Value> {
    let answer: Map<String, Value> = (holes.iter())
        .filter_map(|hole| Some((hole.name.clone(), hole.default.clone()?)))
        .collect();
    vec![Value::Object(answer)]
}

fn call_text(node: PyNode<'_>) -> Option<&str> {
    call_around(node).map(PyNode::text)
}

/// The parts of a [`FixPlan`] that its kind decides.
struct Questions {
    holes: Vec<HoleSpec>,
    evidence: Value,
    candidates: Vec<Value>,
}

impl Questions {
    /// Questions whose only likely answer is their defaults.
    fn with_defaults(holes: Vec<HoleSpec>, evidence: Value) -> Self {
        let candidates = defaults(&holes);
        Self {
            holes,
            evidence,
            candidates,
        }
    }
}

impl FixPlanSpec {
    /// The plan for the finding at `node`. `None` for a plan that needs more than its file.
    pub fn ask(&self, node: PyNode<'_>) -> Option<FixPlan> {
        let Questions {
            holes,
            evidence,
            candidates,
        } = match self {
            Self::InjectCallArg {
                target_kwarg,
                positional_index,
                default_value,
                evidence,
                ..
            } => {
                let hole = HoleSpec {
                    default: default_value.clone().map(Value::from),
                    ..HoleSpec::new("expr", EXPRESSION)
                };
                Questions {
                    candidates: (default_value.iter())
                        .map(|value| json!({ "expr": value }))
                        .collect(),
                    holes: vec![hole],
                    evidence: json!({
                        "target_kwarg": target_kwarg,
                        "positional_index": positional_index,
                        "call": call_text(node),
                        "ranked_variables": likely_names(node, *evidence),
                    }),
                }
            }
            Self::ChooseKwargEnum {
                kwarg,
                choices,
                replace_existing,
                ..
            } => Questions {
                holes: vec![HoleSpec {
                    default: choices.first().cloned().map(Value::from),
                    ..HoleSpec::choice("value", choices.iter().cloned())
                }],
                evidence: json!({
                    "kwarg": kwarg,
                    "replace_existing": replace_existing,
                    "call": call_text(node),
                }),
                candidates: (choices.iter())
                    .map(|choice| json!({ "value": choice }))
                    .collect(),
            },
            Self::ReplaceCallArgs {
                slots,
                extra_kwargs,
                evidence,
                ..
            } => {
                let names = likely_names(node, *evidence);
                let default = |(index, slot): (usize, &super::ArgSlotSpec)| {
                    let likely = names.get(index).or_else(|| names.first()).copied();
                    let default = slot.default.as_deref().or(likely).unwrap_or(&slot.name);
                    expression(&slot.name, default)
                };
                Questions::with_defaults(
                    slots.iter().enumerate().map(default).collect(),
                    json!({
                        "slots": slots,
                        "extra_kwargs": extra_kwargs,
                        "call": call_text(node),
                        "ranked_variables": names,
                    }),
                )
            }
            Self::InsertStatementBefore {
                template,
                default_value,
                evidence,
            } => {
                let names = likely_names(node, *evidence);
                let likely = names.first().copied().unwrap_or("y_train");
                Questions::with_defaults(
                    vec![expression(
                        "expr",
                        default_value.as_deref().unwrap_or(likely),
                    )],
                    json!({ "template": template, "ranked_variables": names }),
                )
            }
            Self::InjectBindingArg {
                target_kwarg,
                target_mode,
                default_value,
                evidence,
            } => {
                let names = likely_names(node, *evidence);
                let likely = names.first().copied().unwrap_or("1");
                Questions::with_defaults(
                    vec![expression(
                        "expr",
                        default_value.as_deref().unwrap_or(likely),
                    )],
                    json!({
                        "target_kwarg": target_kwarg,
                        "target_mode": target_mode,
                        "ranked_variables": names,
                    }),
                )
            }
            Self::ChainReceiverMethod {
                mode,
                method,
                evidence,
            } => Questions::with_defaults(
                chain_holes(*mode),
                json!({
                    "mode": mode,
                    "method": method,
                    "ranked_variables": likely_names(node, *evidence),
                }),
            ),
            Self::RewriteCallTarget { mode, evidence } => {
                let names = likely_names(node, *evidence);
                Questions::with_defaults(
                    rewrite_holes(*mode, names.first().copied()),
                    json!({ "mode": mode, "ranked_variables": names }),
                )
            }
            Self::RenameSymbol => {
                let is_definition = matches!(
                    node.kind(),
                    SynKind::FunctionDefinition | SynKind::ClassDefinition
                );
                let name = node.field(SynField::Name).filter(|_| is_definition);
                Questions {
                    holes: vec![HoleSpec::new("new_name", "identifier")],
                    evidence: json!({ "current_name": name.unwrap_or(node).text() }),
                    candidates: Vec::new(),
                }
            }
            Self::ExtractTypedSchema { .. } => schema(node),
            Self::AddNewTypes => {
                let parameters = id_parameters(node);
                let types: Vec<Value> = (parameters.iter())
                    .map(|(name, base)| {
                        json!({
                            "param": name,
                            "type_name": pascal_case(name).unwrap_or_else(|| "EntityId".to_owned()),
                            "base_type": base,
                        })
                    })
                    .collect();
                Questions::with_defaults(
                    vec![HoleSpec::new("types", "newtype-list").or(types)],
                    json!({ "id_parameters": parameters }),
                )
            }
            Self::ReplaceKwargEnumDtype => {
                let mut categories: Vec<String> = Vec::new();
                for text in (call_around(node).into_iter())
                    .flat_map(PyNode::dfs)
                    .filter_map(python_string_literal)
                {
                    if !categories.contains(&text) {
                        categories.push(text);
                    }
                }
                if categories.is_empty() {
                    categories.push("category_a".to_owned());
                }
                Questions::with_defaults(
                    vec![HoleSpec::new("categories", "string-list").or(categories.clone())],
                    json!({ "inferred_categories": categories }),
                )
            }
            Self::CastBinaryOperand => {
                let adds =
                    (node.field(SynField::Operator)).is_some_and(|operator| operator.text() == "+");
                let types: &[&str] = if adds {
                    &["pl.Float64", "pl.Int64", "pl.String"]
                } else {
                    &["pl.Float64", "pl.Int64"]
                };
                Questions::with_defaults(
                    vec![
                        choice("side", &["left", "right"], "left"),
                        choice("dtype", types, "pl.Float64"),
                    ],
                    json!({ "expr": node.text() }),
                )
            }
            Self::PrependStringPrefix => Questions::with_defaults(
                vec![HoleSpec::new("prefix", "static-string").or("Unexpected error: ")],
                json!({ "node": node.text() }),
            ),
            Self::ExtractLookupTable => {
                let entries = json!([{ "key": "default", "value": "resolved_key" }]);
                Questions::with_defaults(
                    vec![
                        HoleSpec::new("table_name", "identifier").or("KEY_MAP"),
                        HoleSpec::new("entries", "entry-list").or(entries),
                    ],
                    json!({ "fstring": node.text() }),
                )
            }
            Self::ScaleComparisonSide => Questions::with_defaults(
                vec![
                    choice("side", &["right", "left"], "right"),
                    expression("factor", "1.0"),
                ],
                json!({ "comparison": node.text() }),
            ),
            Self::RouteSampleWeight => Questions::with_defaults(
                vec![choice("routing_scope", &["context", "global"], "context")],
                json!({ "call": node.text() }),
            ),
            Self::DeferImportSideEffect => defer(node),
            Self::MigrateScopeRng => legacy_random(node),
            Self::ReplaceNode {
                choices,
                default_value,
                example,
                target,
            } => replacement(
                node,
                choices,
                default_value.as_deref(),
                example.as_deref(),
                *target,
            ),
            Self::RemoveProjectDependency => Questions {
                holes: vec![HoleSpec::new("package", "string")],
                evidence: json!({}),
                candidates: Vec::new(),
            },
            Self::DeleteUnreferencedDef => {
                let evidence = json!({ "snippet": node.text() });
                return Some(FixPlan::deletion(self.kind(), evidence));
            }
            Self::RefactorBrief { contract, verify } => Questions {
                holes: vec![HoleSpec::new("replacement", "python-block")],
                evidence: json!({
                    "contract": contract,
                    "verify": verify,
                    "snippet": refactor_target(node).unwrap_or(node).text(),
                }),
                candidates: Vec::new(),
            },
            Self::RenameModule | Self::DeleteOrphanedModule => return None,
        };
        Some(FixPlan {
            kind: self.kind(),
            holes,
            evidence,
            candidates,
        })
    }
}

fn chain_holes(mode: ChainMethodMode) -> Vec<HoleSpec> {
    let holes: &[(&str, &str)] = match mode {
        ChainMethodMode::InsertBeforeHead => &[("expr", "\"id\"")],
        ChainMethodMode::PrependBeforeCall => &[("expr", "\"1D\"")],
        ChainMethodMode::StackToMelt => &[("var_name", "\"metric\""), ("value_name", "\"value\"")],
        ChainMethodMode::PolarsUpsample => &[("time_column", "\"date\""), ("every", "\"1d\"")],
        ChainMethodMode::PolarsRollingBy => &[("by", "\"date\""), ("window_size", "\"7d\"")],
        ChainMethodMode::GroupbyRolling => &[("group_col", "\"zone\"")],
        ChainMethodMode::GroupedTimeLag => &[("id_col", "\"unique_id\""), ("time_col", "\"ds\"")],
        ChainMethodMode::CalendarFreqLag => &[("freq", "\"D\"")],
    };
    (holes.iter())
        .map(|(name, default)| expression(name, default))
        .collect()
}

fn rewrite_holes(mode: RewriteTargetMode, likely: Option<&str>) -> Vec<HoleSpec> {
    match mode {
        RewriteTargetMode::ShapBarPlot => {
            vec![expression("expr", likely.unwrap_or("explanation"))]
        }
        RewriteTargetMode::Iv2sls => ["exog", "endog", "instruments"]
            .map(|name| expression(name, name))
            .into(),
        RewriteTargetMode::ReplaceMapeMetric => {
            vec![choice("metric", &["mae", "mase", "rmsse"], "mae")]
        }
        RewriteTargetMode::BootstrapBagging => vec![choice(
            "bagging_class",
            &["BaggingRegressor", "BaggingClassifier"],
            "BaggingRegressor",
        )],
        RewriteTargetMode::WaldTestRestrictions => {
            vec![expression("restrictions", "\"x1 = 0\"")]
        }
    }
}

fn replacement(
    node: PyNode<'_>,
    choices: &[String],
    default: Option<&str>,
    example: Option<&str>,
    target: ReplaceTarget,
) -> Questions {
    let replaced = replace_target(node, target).unwrap_or(node);
    let kind = match target {
        _ if !choices.is_empty() => "enum",
        ReplaceTarget::Statement | ReplaceTarget::Import => "python-stmt",
        _ => EXPRESSION,
    };
    let other = default.filter(|default| !choices.iter().any(|choice| choice == default));
    let first = default.or_else(|| choices.first().map(String::as_str));
    let mut evidence = json!({
        "current_source": replaced.text(),
        "node_kind": replaced.kind().name(),
    });
    if let Some(example) = example {
        evidence["example"] = example.into();
    }
    Questions {
        holes: vec![HoleSpec {
            choices: choices.to_vec(),
            default: first.map(Value::from),
            ..HoleSpec::new("replacement", kind)
        }],
        evidence,
        candidates: (other.into_iter())
            .chain(choices.iter().map(String::as_str))
            .map(|code| json!({ "replacement": code }))
            .collect(),
    }
}

fn defer(node: PyNode<'_>) -> Questions {
    let source = node.source();
    let has_main = node.root().children().any(|child| {
        child.kind() == SynKind::FunctionDefinition
            && (child.field(SynField::Name)).is_some_and(|name| name.text() == "main")
    });
    let strategies = [
        ("guard_main", "main"),
        ("wrap_main", "main"),
        ("wrap_helper", "setup_runtime"),
    ];
    Questions {
        holes: vec![
            choice(
                "strategy",
                &strategies.map(|(strategy, _)| strategy),
                "guard_main",
            ),
            HoleSpec::new("func_name", "identifier").or("main"),
        ],
        evidence: json!({
            "statement": top_level_statement(node).map(PyNode::text),
            "has_main_function": has_main,
            "has_main_guard": source.contains("__name__") && source.contains("__main__"),
        }),
        candidates: (strategies.iter())
            .map(|(strategy, name)| json!({ "strategy": strategy, "func_name": name }))
            .collect(),
    }
}

fn legacy_random(node: PyNode<'_>) -> Questions {
    let found = LegacyRandom::around(node);
    let scopes: &[&str] = if found.in_function {
        &["local", "param"]
    } else {
        &["local"]
    };
    Questions {
        holes: vec![
            choice("scope", scopes, "local"),
            expression("seed", "0"),
            HoleSpec::new("var_name", "identifier").or("rng"),
        ],
        evidence: json!({
            "np_alias": found.numpy,
            "legacy_call_count": found.draws,
            "has_seed_call": found.is_seeded,
            "in_function": found.in_function,
            "existing_params": found.parameters,
        }),
        candidates: (scopes.iter())
            .map(|scope| json!({ "scope": scope, "seed": "0", "var_name": "rng" }))
            .collect(),
    }
}

/// The parameters whose name and type say that they are an identifier, with their types.
fn id_parameters(function: PyNode<'_>) -> Vec<(&str, &str)> {
    (function.field(SynField::Parameters).into_iter())
        .flat_map(PyNode::named_children)
        .filter(is_typed_parameter)
        .filter_map(|parameter| {
            let name = parameter_name(parameter)?;
            let base = parameter.field(SynField::Type)?.text();
            ((name == "id" || name.ends_with("_id")) && matches!(base, "str" | "int"))
                .then_some((name, base))
        })
        .collect()
}

/// `user_id` as `UserId`. `None` when nothing is left.
fn pascal_case(snake: &str) -> Option<String> {
    let mut name = String::new();
    for word in snake.split('_') {
        let mut letters = word.chars();
        name.extend(letters.next().map(|first| first.to_ascii_uppercase()));
        name.extend(letters);
    }
    (!name.is_empty()).then_some(name)
}

fn schema(node: PyNode<'_>) -> Questions {
    let function = (node.ancestors()).find(|around| around.kind() == SynKind::FunctionDefinition);
    let name = function
        .and_then(|function| function.field(SynField::Name))
        .map(PyNode::text);
    let parameter = (node.ancestors())
        .find(is_typed_parameter)
        .and_then(parameter_name);
    let type_name = schema_name(name, parameter);
    let fields: Vec<Value> = (schema_fields(function, parameter).into_iter())
        .map(|(name, kind)| json!({ "name": name, "type": kind }))
        .collect();
    Questions {
        candidates: ["TypedDict", "NamedTuple"]
            .map(|kind| json!({ "type_name": type_name, "kind": kind, "fields": fields }))
            .into(),
        holes: vec![
            HoleSpec::new("type_name", "identifier").or(type_name),
            choice("kind", &["TypedDict", "NamedTuple"], "TypedDict"),
            HoleSpec::new("fields", "field-list").or(fields.clone()),
        ],
        evidence: json!({
            "function": name,
            "parameter": parameter,
            "inferred_fields": fields,
        }),
    }
}

/// A name for the type of `parameter`, or else for what `function` returns.
fn schema_name(function: Option<&str>, parameter: Option<&str>) -> String {
    let says_nothing = |name: &&str| {
        matches!(
            *name,
            "d" | "data" | "obj" | "x" | "kwargs" | "params" | "cfg"
        )
    };
    let base = parameter.filter(|name| !says_nothing(name)).or(function);
    let name = base
        .and_then(pascal_case)
        .unwrap_or_else(|| "Record".to_owned());
    if ["Spec", "Config", "Record"]
        .iter()
        .any(|end| name.ends_with(end))
    {
        name
    } else {
        format!("{name}Record")
    }
}

/// The keys that `function` reads from its `parameter`, with the types of their defaults.
fn schema_fields(
    function: Option<PyNode<'_>>,
    parameter: Option<&str>,
) -> BTreeMap<String, &'static str> {
    let mut fields: BTreeMap<String, &'static str> = BTreeMap::new();
    for node in function.into_iter().flat_map(PyNode::dfs) {
        let read = if node.kind() == SynKind::Subscript {
            let (value, key) = (node.field(SynField::Value), node.field(SynField::Subscript));
            value.zip(key).map(|(value, key)| (value, key, None))
        } else if calls_method(node, &["get", "setdefault", "pop"]) {
            let mut arguments =
                (node.field(SynField::Arguments).into_iter()).flat_map(code_children);
            let value = call_receiver(node);
            let key = arguments.next();
            (value.zip(key)).map(|(value, key)| (value, key, arguments.next()))
        } else {
            None
        };
        if let Some((value, key, default)) = read
            && Some(value.text()) == parameter
            && let Some(key) = python_string_literal(key)
        {
            let kind = fields.entry(key).or_insert("Any");
            if *kind == "Any" {
                *kind = default.map_or("Any", literal_type);
            }
        }
    }
    if fields.is_empty() {
        fields.insert("value".to_owned(), "Any");
    }
    fields
}

fn literal_type(node: PyNode<'_>) -> &'static str {
    match node.kind() {
        SynKind::Integer => "int",
        SynKind::Float => "float",
        SynKind::String | SynKind::ConcatenatedString => "str",
        SynKind::True | SynKind::False => "bool",
        SynKind::List => "list[Any]",
        _ => "Any",
    }
}
