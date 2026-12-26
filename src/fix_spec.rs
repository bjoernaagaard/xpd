//! Rules whose fixes change several files, and the plans that rules without a `fixPlan` get.

pub(crate) use xpd_fix::plan::{
    ArgSlotSpec, BindingTargetMode, ChainMethodMode, EvidenceKind, FixPlanKind, FixPlanSpec,
    ReplaceTarget, RewriteTargetMode, SchemaTargetMode,
};

/// Python rule names whose unsafe autofixes run as cross-file workspace rewrites.
pub(crate) const PYTHON_WORKSPACE_FIX_RULES: [&str; 5] = [
    "import-alias",
    "module-private-name",
    "pass-through-function",
    "symbol-alias",
    "wildcard-import",
];

/// Whether `(package, name)` is one of the Python cross-file workspace autofix rules.
pub(crate) fn is_python_workspace_fix_rule(package: &str, name: &str) -> bool {
    package == "python" && PYTHON_WORKSPACE_FIX_RULES.contains(&name)
}

/// Default `RefactorBrief` plan emitted for `optimize/*` findings without a direct single-file fix.
pub(crate) fn optimize_refactor_brief(rule: &str) -> FixPlanSpec {
    let contract = match rule {
        "repeated-call" => {
            "Hoist the repeated pure call into one local variable at the lowest safe enclosing scope and reuse it without changing control-flow or exception semantics."
        }
        "repeated-mask" => {
            "Bind the repeated boolean mask or masked slice once at the lowest safe enclosing scope and reuse the local variable."
        }
        "loop-invariant-call" => {
            "Hoist the loop-invariant call outside the loop or comprehension while preserving any conditional guard or exception handling."
        }
        "materialized-for-one" => {
            "Replace the full sort, diff, or cumulative materialization with a single-pass selection (min, max, argmin, argmax, nsmallest, nlargest, or direct element arithmetic)."
        }
        "linear-scan-in-loop" => {
            "Pre-index the looped membership list or repeated frame filter into a set or grouped mapping before the loop."
        }
        _ => "Refactor the flagged optimization finding while preserving observable behavior.",
    };
    FixPlanSpec::RefactorBrief {
        contract: contract.to_owned(),
        verify: Some("uvx xpd@latest check <file> --rule optimize".to_owned()),
    }
}

/// Fallback `RefactorBrief` plan emitted when a Python rule's direct fix declines a complex shape.
pub(crate) fn rule_refactor_brief(id: &crate::rule_id::RuleId, message: &str) -> FixPlanSpec {
    let summary = message.trim();
    let contract = if summary.is_empty() {
        format!(
            "Refactor the flagged `{id}` site so the finding clears while preserving observable behavior."
        )
    } else {
        format!(
            "Resolve `{id}` at the flagged site without changing observable behavior: {summary}"
        )
    };
    FixPlanSpec::RefactorBrief {
        contract,
        verify: Some(format!("uvx xpd@latest check <file> --rule {id}")),
    }
}
