//! Static AST detectors and inventory extraction for `DSPy` 3.5 programs.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::ledger::python_ast::{
    assignments, call_receiver, called_method_name, enclosing_scope, identifier, imports_of,
    local_nodes, positional_call_args, resolved_call, resolved_name, scope_qualified_name,
};
use crate::ledger::{FindingPlace, LedgerFinding, finding_id};
use crate::names::{Binding, origin};
use crate::syntax::{Node, keyword_arg};

use super::Kind;

/// `DSPy` 3.5 predictor and module constructors that hold optimizable state.
const DSPY_PREDICTOR_CONSTRUCTORS: &[&str] = &[
    "dspy.Predict",
    "dspy.ChainOfThought",
    "dspy.ReAct",
    "dspy.ProgramOfThought",
    "dspy.MultiChainComparison",
    "dspy.Refine",
    "dspy.BestOfN",
    "dspy.RLM",
    "dspy.Flex",
    "dspy.CodeAct",
];

/// Static inventory entry for one `dspy.Module` subclass.
#[derive(Debug, Serialize)]
pub(super) struct ModuleSummary {
    pub(super) id: String,
    pub(super) file: String,
    pub(super) line: usize,
    pub(super) name: String,
    pub(super) predictors: usize,
}

/// Static inventory entry for one `dspy.Signature` subclass.
#[derive(Debug, Serialize)]
pub(super) struct SignatureSummary {
    pub(super) file: String,
    pub(super) line: usize,
    pub(super) name: String,
}

/// Returns whether a parsed Python module imports `dspy` or any `dspy.*` submodule.
pub(super) fn file_imports_dspy(root: &Node<'_>) -> bool {
    root.dfs().any(|node| {
        matches!(
            node.kind().as_ref(),
            "import_statement" | "import_from_statement"
        ) && imports_of(&node)
            .into_iter()
            .any(|(_, target)| target == "dspy" || target.starts_with("dspy."))
    })
}

/// Returns whether `class_node` inherits directly from `dspy.Module`.
fn is_dspy_module_class(class_node: &Node<'_>) -> bool {
    class_node.kind() == "class_definition"
        && class_node.field("superclasses").is_some_and(|bases| {
            bases.named_children().any(|base| {
                resolved_name(&base).is_some_and(|name| {
                    name == "dspy.Module"
                        || (name.starts_with("dspy.") && name.ends_with(".Module"))
                })
            })
        })
}

/// Returns whether `class_node` inherits directly from `dspy.Signature`.
fn is_dspy_signature_class(class_node: &Node<'_>) -> bool {
    class_node.kind() == "class_definition"
        && class_node.field("superclasses").is_some_and(|bases| {
            bases.named_children().any(|base| {
                resolved_name(&base).is_some_and(|name| {
                    name == "dspy.Signature"
                        || (name.starts_with("dspy.") && name.ends_with(".Signature"))
                })
            })
        })
}

/// Returns whether `call` constructs a `DSPy` predictor or stateful module.
fn predictor_constructor_name(call: &Node<'_>) -> Option<String> {
    let resolved = resolved_call(call)?;
    if DSPY_PREDICTOR_CONSTRUCTORS.contains(&resolved.as_str()) {
        return Some(resolved);
    }
    if resolved.starts_with("dspy.predict.") {
        let leaf = resolved.rsplit('.').next()?;
        if matches!(
            leaf,
            "Predict"
                | "ChainOfThought"
                | "ReAct"
                | "ProgramOfThought"
                | "MultiChainComparison"
                | "Refine"
                | "BestOfN"
                | "RLM"
                | "Flex"
                | "CodeAct"
        ) {
            return Some(format!("dspy.{leaf}"));
        }
    }
    None
}

/// Collects `self.<attr>` names assigned to `DSPy` predictors inside `init_fn`.
fn init_predictor_attrs(init_fn: &Node<'_>) -> BTreeSet<String> {
    let mut attrs = BTreeSet::new();
    for node in local_nodes(init_fn) {
        let Some((left, right)) = assignments(&node) else {
            continue;
        };
        if left.kind() != "attribute" {
            continue;
        }
        let is_self = left
            .field("object")
            .as_ref()
            .and_then(identifier)
            .as_deref()
            == Some("self");
        if !is_self {
            continue;
        }
        let Some(attr_name) = left.field("attribute").map(|attr| attr.text().into_owned()) else {
            continue;
        };
        if right.kind() == "call" && predictor_constructor_name(&right).is_some() {
            attrs.insert(attr_name);
        }
    }
    attrs
}

/// Finds a direct method definition with `method_name` inside `class_node`.
fn class_method<'t>(class_node: &Node<'t>, method_name: &str) -> Option<Node<'t>> {
    let body = class_node.field("body")?;
    for child in body.named_children() {
        let candidate = if child.kind() == "decorated_definition" {
            child.field("definition")
        } else {
            Some(child)
        };
        if let Some(func) = candidate
            && func.kind() == "function_definition"
            && func
                .field("name")
                .is_some_and(|name| name.text() == method_name)
        {
            return Some(func);
        }
    }
    None
}

/// Collects module and signature inventories for one parsed `DSPy` file.
pub(super) fn inventory_file(
    root: &Node<'_>,
    file: &str,
) -> (Vec<ModuleSummary>, Vec<SignatureSummary>) {
    let mut modules = Vec::new();
    let mut signatures = Vec::new();
    let mut occurrences: BTreeMap<String, usize> = BTreeMap::new();
    for node in root.dfs() {
        if node.kind() != "class_definition" {
            continue;
        }
        let Some(name) = node.field("name").map(|n| n.text().into_owned()) else {
            continue;
        };
        let line = node.start_pos().line() + 1;
        if is_dspy_module_class(&node) {
            let qualified = scope_qualified_name(&node, &name);
            let count = occurrences.entry(qualified.clone()).or_insert(0);
            *count += 1;
            let predictors = class_method(&node, "__init__")
                .map_or(0, |init_fn| init_predictor_attrs(&init_fn).len());
            modules.push(ModuleSummary {
                id: finding_id("module", &format!("{file}\n{qualified}"), *count),
                file: file.to_owned(),
                line,
                name: qualified,
                predictors,
            });
        } else if is_dspy_signature_class(&node) {
            signatures.push(SignatureSummary {
                file: file.to_owned(),
                line,
                name: scope_qualified_name(&node, &name),
            });
        }
    }
    (modules, signatures)
}

/// Collects all AST-level `DSPy` findings for one parsed `DSPy` file.
pub(super) fn scan_ast_findings(
    root: &Node<'_>,
    file: &str,
    shown: &str,
) -> Vec<LedgerFinding<Kind>> {
    let mut findings = Vec::new();
    for class_node in root.dfs().filter(|node| is_dspy_module_class(node)) {
        let class_name = class_node
            .field("name")
            .map_or_else(|| "Module".to_owned(), |n| n.text().into_owned());
        check_missing_super_init(&class_node, &class_name, file, shown, &mut findings);
        check_lm_bound_in_module(&class_node, &class_name, file, shown, &mut findings);
        check_threadpool_in_module(&class_node, &class_name, file, shown, &mut findings);
        let init_attrs = class_method(&class_node, "__init__")
            .map(|init_fn| init_predictor_attrs(&init_fn))
            .unwrap_or_default();
        if let Some(forward_fn) = class_method(&class_node, "forward") {
            check_predictor_in_forward(&forward_fn, &class_name, file, shown, &mut findings);
            check_sequential_predictor_loop(
                &forward_fn,
                &class_name,
                &init_attrs,
                file,
                shown,
                &mut findings,
            );
        }
    }
    check_json_loads_on_prediction(root, file, shown, &mut findings);
    findings
}

/// Flags `dspy.Module` subclasses that define `__init__` without calling `super().__init__()`.
fn check_missing_super_init(
    class_node: &Node<'_>,
    class_name: &str,
    file: &str,
    shown: &str,
    findings: &mut Vec<LedgerFinding<Kind>>,
) {
    let Some(init_fn) = class_method(class_node, "__init__") else {
        return;
    };
    let calls_super_init = local_nodes(&init_fn).any(|node| {
        if node.kind() != "call" || called_method_name(&node).as_deref() != Some("__init__") {
            return false;
        }
        let Some(receiver) = call_receiver(&node) else {
            return false;
        };
        let is_super = receiver.kind() == "call"
            && receiver
                .field("function")
                .as_ref()
                .and_then(identifier)
                .as_deref()
                == Some("super");
        let is_module_base = resolved_name(&receiver).is_some_and(|name| {
            name == "dspy.Module" || (name.starts_with("dspy.") && name.ends_with(".Module"))
        });
        is_super || is_module_base
    });
    if !calls_super_init {
        let line = init_fn.start_pos().line() + 1;
        findings.push(LedgerFinding {
            kind: Kind::MissingSuperInit,
            key: format!("{file}\nmissing-super-init\n{class_name}"),
            places: vec![FindingPlace::line(shown, line)],
            evidence: format!(
                "{class_name}.__init__ does not call super().__init__(), which prevents DSPy from tracking predictors and callbacks."
            ),
            weight: 3,
        });
    }
}

/// Flags `dspy.LM(...)`, `.set_lm(...)`, or `dspy.configure(lm=...)` inside a `dspy.Module`.
fn check_lm_bound_in_module(
    class_node: &Node<'_>,
    class_name: &str,
    file: &str,
    shown: &str,
    findings: &mut Vec<LedgerFinding<Kind>>,
) {
    for node in class_node.dfs().filter(|node| node.kind() == "call") {
        let resolved = resolved_call(&node);
        let method = called_method_name(&node);
        let label = if resolved.as_deref() == Some("dspy.LM") {
            Some("dspy.LM(...)")
        } else if method.as_deref() == Some("set_lm") {
            Some("set_lm(...)")
        } else if resolved.as_deref() == Some("dspy.configure")
            && keyword_arg(&node, "lm").is_some()
        {
            Some("dspy.configure(lm=...)")
        } else {
            None
        };
        let Some(label) = label else {
            continue;
        };
        let line = node.start_pos().line() + 1;
        let anchor = scope_qualified_name(&node, label);
        findings.push(LedgerFinding {
            kind: Kind::LmBoundInModule,
            key: format!("{file}\nlm-bound-in-module\n{anchor}"),
            places: vec![FindingPlace::line(shown, line)],
            evidence: format!(
                "{class_name} calls {label} inside a dspy.Module, baking LM state into dump_state()/program.json. Bind LMs outside the module via set_lm or dspy.context."
            ),
            weight: 4,
        });
    }
}

/// Flags `ThreadPoolExecutor` or `threading.Thread` inside a `dspy.Module` subclass.
fn check_threadpool_in_module(
    class_node: &Node<'_>,
    class_name: &str,
    file: &str,
    shown: &str,
    findings: &mut Vec<LedgerFinding<Kind>>,
) {
    for node in class_node.dfs().filter(|node| node.kind() == "call") {
        let resolved = resolved_call(&node);
        let is_threadpool = resolved.as_deref().is_some_and(|name| {
            matches!(
                name,
                "concurrent.futures.ThreadPoolExecutor"
                    | "concurrent.futures.thread.ThreadPoolExecutor"
                    | "threading.Thread"
            )
        });
        if !is_threadpool {
            continue;
        }
        let line = node.start_pos().line() + 1;
        let call_name = resolved.unwrap_or_default();
        let anchor = scope_qualified_name(&node, &call_name);
        findings.push(LedgerFinding {
            kind: Kind::ThreadpoolLosesContext,
            key: format!("{file}\nthreadpool-loses-context\n{anchor}"),
            places: vec![FindingPlace::line(shown, line)],
            evidence: format!(
                "{class_name} uses {call_name}, which drops dspy.context across worker threads. Use dspy.Parallel or Module.batch(...) instead."
            ),
            weight: 4,
        });
    }
}

/// Flags instantiating `DSPy` predictors or sub-modules inside `forward()`.
fn check_predictor_in_forward(
    forward_fn: &Node<'_>,
    class_name: &str,
    file: &str,
    shown: &str,
    findings: &mut Vec<LedgerFinding<Kind>>,
) {
    for node in local_nodes(forward_fn).filter(|node| node.kind() == "call") {
        let Some(constructor) = predictor_constructor_name(&node) else {
            continue;
        };
        let line = node.start_pos().line() + 1;
        let anchor = scope_qualified_name(&node, &constructor);
        findings.push(LedgerFinding {
            kind: Kind::PredictorInForward,
            key: format!("{file}\npredictor-in-forward\n{anchor}"),
            places: vec![FindingPlace::line(shown, line)],
            evidence: format!(
                "{class_name}.forward instantiates {constructor}(...), hiding it from named_predictors(), GEPA/MIPROv2 optimization, and dump_state(). Initialize it in __init__()."
            ),
            weight: 3,
        });
    }
}

/// Flags `for` loops in `forward()` that sequentially call an `__init__` predictor without early exit.
fn check_sequential_predictor_loop(
    forward_fn: &Node<'_>,
    class_name: &str,
    init_attrs: &BTreeSet<String>,
    file: &str,
    shown: &str,
    findings: &mut Vec<LedgerFinding<Kind>>,
) {
    if init_attrs.is_empty() {
        return;
    }
    for loop_node in local_nodes(forward_fn).filter(|node| node.kind() == "for_statement") {
        let iterates_range = loop_node.field("right").is_some_and(|iter_expr| {
            iter_expr.kind() == "call"
                && iter_expr
                    .field("function")
                    .as_ref()
                    .and_then(identifier)
                    .as_deref()
                    == Some("range")
        });
        if iterates_range {
            continue;
        }
        let Some(body) = loop_node.field("body") else {
            continue;
        };
        let has_early_exit = body.dfs().any(|inner| {
            matches!(
                inner.kind().as_ref(),
                "break_statement" | "return_statement"
            )
        });
        if has_early_exit {
            continue;
        }
        let called_attr = body.dfs().find_map(|inner| {
            if inner.kind() != "call" {
                return None;
            }
            let func = inner.field("function")?;
            if func.kind() != "attribute" {
                return None;
            }
            let is_self = func
                .field("object")
                .as_ref()
                .and_then(identifier)
                .as_deref()
                == Some("self");
            let attr = func.field("attribute")?.text().into_owned();
            (is_self && init_attrs.contains(&attr)).then_some(attr)
        });
        let Some(attr) = called_attr else {
            continue;
        };
        let line = loop_node.start_pos().line() + 1;
        let anchor = scope_qualified_name(&loop_node, &format!("self.{attr}"));
        findings.push(LedgerFinding {
            kind: Kind::SequentialPredictorLoop,
            key: format!("{file}\nsequential-predictor-loop\n{anchor}"),
            places: vec![FindingPlace::line(shown, line)],
            evidence: format!(
                "{class_name}.forward calls self.{attr}(...) inside a for-loop sequentially. Use dspy.Parallel or Module.batch(...) for concurrent fan-out."
            ),
            weight: 2,
        });
    }
}

/// Returns whether `expr` originates from a `DSPy` predictor call or a `dspy.Prediction` parameter.
fn is_prediction_source(expr: &Node<'_>) -> bool {
    if expr.kind() == "call" {
        if predictor_constructor_name(expr).is_some() {
            return true;
        }
        if let Some(func) = expr.field("function")
            && func.kind() == "attribute"
            && func
                .field("object")
                .as_ref()
                .and_then(identifier)
                .as_deref()
                == Some("self")
            && expr
                .ancestors()
                .find(|anc| anc.kind() == "class_definition")
                .is_some_and(|class_node| is_dspy_module_class(&class_node))
        {
            return true;
        }
    }
    if expr.kind() != "identifier" {
        return false;
    }
    let Some(bound) = origin(expr) else {
        return false;
    };
    if bound
        .annotation
        .is_some_and(|ty| ty.text().contains("Prediction"))
    {
        return true;
    }
    match bound.binding {
        Binding::Assigned(Some(value)) => {
            let same_scope = enclosing_scope(expr).map(|s| s.node_id())
                == enclosing_scope(&value).map(|s| s.node_id());
            same_scope && value.kind() == "call" && is_prediction_source(&value)
        }
        Binding::Assigned(None) | Binding::Parameter(_) => false,
    }
}

/// Flags `json.loads(pred.field)` on outputs of `DSPy` predictors or `dspy.Prediction` values.
fn check_json_loads_on_prediction(
    root: &Node<'_>,
    file: &str,
    shown: &str,
    findings: &mut Vec<LedgerFinding<Kind>>,
) {
    for node in root.dfs().filter(|node| node.kind() == "call") {
        if resolved_call(&node).as_deref() != Some("json.loads") {
            continue;
        }
        let Some(first_arg) = positional_call_args(&node).into_iter().next() else {
            continue;
        };
        if first_arg.kind() != "attribute" {
            continue;
        }
        let Some(object) = first_arg.field("object") else {
            continue;
        };
        if !is_prediction_source(&object) {
            continue;
        }
        let line = node.start_pos().line() + 1;
        let field_text = first_arg.text().into_owned();
        let anchor = scope_qualified_name(&node, &field_text);
        findings.push(LedgerFinding {
            kind: Kind::JsonLoadsOnPrediction,
            key: format!("{file}\njson-loads-on-prediction\n{anchor}"),
            places: vec![FindingPlace::line(shown, line)],
            evidence: format!(
                "json.loads({field_text}) parses raw LM text manually. Declare a typed Pydantic BaseModel output field on dspy.Signature and use dspy.JSONAdapter()."
            ),
            weight: 2,
        });
    }
}
