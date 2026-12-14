//! Rule-level typed-hole fix plan schema (`metadata.fixPlan`) and kind identifiers.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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

/// Stable kebab-case identifier of one parameterized fix-plan kind.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum FixPlanKind {
    InjectCallArg,
    ChooseKwargEnum,
    ReplaceCallArgs,
    InsertStatementBefore,
    InjectBindingArg,
    ChainReceiverMethod,
    RenameModule,
    RenameSymbol,
    ExtractTypedSchema,
    AddNewTypes,
    ReplaceKwargEnumDtype,
    CastBinaryOperand,
    PrependStringPrefix,
    ExtractLookupTable,
    ScaleComparisonSide,
    RouteSampleWeight,
    RewriteCallTarget,
    DeferImportSideEffect,
    MigrateScopeRng,
    AddProjectDependency,
    RemoveProjectDependency,
    ReplaceNode,
    DeleteOrphanedModule,
    DeleteUnreferencedDef,
    RefactorBrief,
}

impl FixPlanKind {
    /// Kebab-case wire name serialized in diagnostics and plan bundles.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::InjectCallArg => "inject-call-arg",
            Self::ChooseKwargEnum => "choose-kwarg-enum",
            Self::ReplaceCallArgs => "replace-call-args",
            Self::InsertStatementBefore => "insert-statement-before",
            Self::InjectBindingArg => "inject-binding-arg",
            Self::ChainReceiverMethod => "chain-receiver-method",
            Self::RenameModule => "rename-module",
            Self::RenameSymbol => "rename-symbol",
            Self::ExtractTypedSchema => "extract-typed-schema",
            Self::AddNewTypes => "add-new-types",
            Self::ReplaceKwargEnumDtype => "replace-kwarg-enum-dtype",
            Self::CastBinaryOperand => "cast-binary-operand",
            Self::PrependStringPrefix => "prepend-string-prefix",
            Self::ExtractLookupTable => "extract-lookup-table",
            Self::ScaleComparisonSide => "scale-comparison-side",
            Self::RouteSampleWeight => "route-sample-weight",
            Self::RewriteCallTarget => "rewrite-call-target",
            Self::DeferImportSideEffect => "defer-import-side-effect",
            Self::MigrateScopeRng => "migrate-scope-rng",
            Self::AddProjectDependency => "add-project-dependency",
            Self::RemoveProjectDependency => "remove-project-dependency",
            Self::ReplaceNode => "replace-node",
            Self::DeleteOrphanedModule => "delete-orphaned-module",
            Self::DeleteUnreferencedDef => "delete-unreferenced-def",
            Self::RefactorBrief => "refactor-brief",
        }
    }
}

/// Which static evidence extractor populates candidates for [`FixPlanSpec::InjectCallArg`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum EvidenceKind {
    GroupCandidates,
    ColumnCandidates,
    ScopeVariables,
}

/// Target mode for [`FixPlanSpec::ExtractTypedSchema`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SchemaTargetMode {
    #[default]
    Annotation,
    WrapJsonReturn,
}

/// AST node target replaced by [`FixPlanSpec::ReplaceNode`].
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ReplaceTarget {
    #[default]
    Node,
    Statement,
    Call,
    Callee,
    KwargValue,
    Import,
}

/// Target slot for [`FixPlanSpec::ReplaceCallArgs`].
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ArgSlotSpec {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) kwarg: Option<String>,
    #[serde(default)]
    pub(crate) positional_index: Option<usize>,
    #[serde(default)]
    pub(crate) default: Option<String>,
    #[serde(default)]
    pub(crate) nested_predict: bool,
}

/// Target location for [`FixPlanSpec::InjectBindingArg`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum BindingTargetMode {
    ReceiverCtor,
    EnclosingInit,
}

/// Operation mode for [`FixPlanSpec::ChainReceiverMethod`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ChainMethodMode {
    InsertBeforeHead,
    PrependBeforeCall,
    StackToMelt,
    PolarsUpsample,
    PolarsRollingBy,
    GroupbyRolling,
    GroupedTimeLag,
    CalendarFreqLag,
}

/// Operation mode for [`FixPlanSpec::RewriteCallTarget`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RewriteTargetMode {
    ShapBarPlot,
    Iv2sls,
    ReplaceMapeMetric,
    BootstrapBagging,
    WaldTestRestrictions,
}

/// Rule-level declaration of a typed-hole fix plan in `metadata.fixPlan`.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum FixPlanSpec {
    InjectCallArg {
        #[serde(default, rename = "targetKwarg")]
        target_kwarg: Option<String>,
        #[serde(default, rename = "altKwarg")]
        alt_kwarg: Option<String>,
        #[serde(default, rename = "positionalIndex")]
        positional_index: Option<usize>,
        #[serde(default, rename = "replaceExisting")]
        replace_existing: bool,
        #[serde(default, rename = "defaultValue")]
        default_value: Option<String>,
        #[serde(default = "default_evidence")]
        evidence: EvidenceKind,
    },
    ChooseKwargEnum {
        kwarg: String,
        #[serde(default, rename = "positionalIndex")]
        positional_index: Option<usize>,
        choices: Vec<String>,
        #[serde(default, rename = "replaceExisting")]
        replace_existing: bool,
        #[serde(default)]
        upsert: bool,
    },
    ReplaceCallArgs {
        slots: Vec<ArgSlotSpec>,
        #[serde(default, rename = "extraKwargs")]
        extra_kwargs: BTreeMap<String, String>,
        #[serde(default, rename = "deleteKwargs")]
        delete_kwargs: Vec<String>,
        #[serde(default = "default_evidence")]
        evidence: EvidenceKind,
    },
    InsertStatementBefore {
        template: String,
        #[serde(default, rename = "defaultValue")]
        default_value: Option<String>,
        #[serde(default = "default_evidence")]
        evidence: EvidenceKind,
    },
    InjectBindingArg {
        #[serde(rename = "targetKwarg")]
        target_kwarg: String,
        #[serde(rename = "targetMode")]
        target_mode: BindingTargetMode,
        #[serde(default, rename = "defaultValue")]
        default_value: Option<String>,
        #[serde(default = "default_evidence")]
        evidence: EvidenceKind,
    },
    ChainReceiverMethod {
        mode: ChainMethodMode,
        #[serde(default)]
        method: Option<String>,
        #[serde(default = "default_evidence")]
        evidence: EvidenceKind,
    },
    RenameModule,
    RenameSymbol,
    ExtractTypedSchema {
        #[serde(default)]
        mode: SchemaTargetMode,
    },
    AddNewTypes,
    ReplaceKwargEnumDtype,
    CastBinaryOperand,
    PrependStringPrefix,
    ExtractLookupTable,
    ScaleComparisonSide,
    RouteSampleWeight,
    RewriteCallTarget {
        mode: RewriteTargetMode,
        #[serde(default = "default_evidence")]
        evidence: EvidenceKind,
    },
    DeferImportSideEffect,
    MigrateScopeRng,
    ReplaceNode {
        #[serde(default)]
        choices: Vec<String>,
        #[serde(default, rename = "defaultValue")]
        default_value: Option<String>,
        #[serde(default)]
        example: Option<String>,
        #[serde(default)]
        target: ReplaceTarget,
    },
    RemoveProjectDependency,
    DeleteOrphanedModule,
    DeleteUnreferencedDef,
    RefactorBrief {
        contract: String,
        #[serde(default)]
        verify: Option<String>,
    },
}

fn default_evidence() -> EvidenceKind {
    EvidenceKind::ScopeVariables
}

impl FixPlanSpec {
    /// Typed kind identifier reported in JSON diagnostics and plan bundles.
    pub(crate) const fn kind(&self) -> FixPlanKind {
        match self {
            Self::InjectCallArg { .. } => FixPlanKind::InjectCallArg,
            Self::ChooseKwargEnum { .. } => FixPlanKind::ChooseKwargEnum,
            Self::ReplaceCallArgs { .. } => FixPlanKind::ReplaceCallArgs,
            Self::InsertStatementBefore { .. } => FixPlanKind::InsertStatementBefore,
            Self::InjectBindingArg { .. } => FixPlanKind::InjectBindingArg,
            Self::ChainReceiverMethod { .. } => FixPlanKind::ChainReceiverMethod,
            Self::RenameModule => FixPlanKind::RenameModule,
            Self::RenameSymbol => FixPlanKind::RenameSymbol,
            Self::ExtractTypedSchema { .. } => FixPlanKind::ExtractTypedSchema,
            Self::AddNewTypes => FixPlanKind::AddNewTypes,
            Self::ReplaceKwargEnumDtype => FixPlanKind::ReplaceKwargEnumDtype,
            Self::CastBinaryOperand => FixPlanKind::CastBinaryOperand,
            Self::PrependStringPrefix => FixPlanKind::PrependStringPrefix,
            Self::ExtractLookupTable => FixPlanKind::ExtractLookupTable,
            Self::ScaleComparisonSide => FixPlanKind::ScaleComparisonSide,
            Self::RouteSampleWeight => FixPlanKind::RouteSampleWeight,
            Self::RewriteCallTarget { .. } => FixPlanKind::RewriteCallTarget,
            Self::DeferImportSideEffect => FixPlanKind::DeferImportSideEffect,
            Self::MigrateScopeRng => FixPlanKind::MigrateScopeRng,
            Self::ReplaceNode { .. } => FixPlanKind::ReplaceNode,
            Self::RemoveProjectDependency => FixPlanKind::RemoveProjectDependency,
            Self::DeleteOrphanedModule => FixPlanKind::DeleteOrphanedModule,
            Self::DeleteUnreferencedDef => FixPlanKind::DeleteUnreferencedDef,
            Self::RefactorBrief { .. } => FixPlanKind::RefactorBrief,
        }
    }

    /// Short kebab-case kind identifier reported in JSON diagnostics and plan bundles.
    pub(crate) const fn kind_name(&self) -> &'static str {
        self.kind().as_str()
    }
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
