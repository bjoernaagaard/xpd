//! What a rule says about its plan in `metadata.fixPlan`, and the published kinds of plans.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Stable kebab-case identifier of one parameterized fix-plan kind.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum FixPlanKind {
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
    pub const fn as_str(self) -> &'static str {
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
pub enum EvidenceKind {
    GroupCandidates,
    ColumnCandidates,
    ScopeVariables,
}

/// Target mode for [`FixPlanSpec::ExtractTypedSchema`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SchemaTargetMode {
    #[default]
    Annotation,
    WrapJsonReturn,
}

/// AST node target replaced by [`FixPlanSpec::ReplaceNode`].
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ReplaceTarget {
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
pub struct ArgSlotSpec {
    pub name: String,
    #[serde(default)]
    pub kwarg: Option<String>,
    #[serde(default)]
    pub positional_index: Option<usize>,
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub nested_predict: bool,
}

/// Target location for [`FixPlanSpec::InjectBindingArg`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BindingTargetMode {
    ReceiverCtor,
    EnclosingInit,
}

/// Operation mode for [`FixPlanSpec::ChainReceiverMethod`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ChainMethodMode {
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
pub enum RewriteTargetMode {
    ShapBarPlot,
    Iv2sls,
    ReplaceMapeMetric,
    BootstrapBagging,
    WaldTestRestrictions,
}

/// Rule-level declaration of a typed-hole fix plan in `metadata.fixPlan`.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum FixPlanSpec {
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
    pub const fn kind(&self) -> FixPlanKind {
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
    pub const fn kind_name(&self) -> &'static str {
        self.kind().as_str()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KINDS: [FixPlanKind; 25] = [
        FixPlanKind::InjectCallArg,
        FixPlanKind::ChooseKwargEnum,
        FixPlanKind::ReplaceCallArgs,
        FixPlanKind::InsertStatementBefore,
        FixPlanKind::InjectBindingArg,
        FixPlanKind::ChainReceiverMethod,
        FixPlanKind::RenameModule,
        FixPlanKind::RenameSymbol,
        FixPlanKind::ExtractTypedSchema,
        FixPlanKind::AddNewTypes,
        FixPlanKind::ReplaceKwargEnumDtype,
        FixPlanKind::CastBinaryOperand,
        FixPlanKind::PrependStringPrefix,
        FixPlanKind::ExtractLookupTable,
        FixPlanKind::ScaleComparisonSide,
        FixPlanKind::RouteSampleWeight,
        FixPlanKind::RewriteCallTarget,
        FixPlanKind::DeferImportSideEffect,
        FixPlanKind::MigrateScopeRng,
        FixPlanKind::AddProjectDependency,
        FixPlanKind::RemoveProjectDependency,
        FixPlanKind::ReplaceNode,
        FixPlanKind::DeleteOrphanedModule,
        FixPlanKind::DeleteUnreferencedDef,
        FixPlanKind::RefactorBrief,
    ];

    #[test]
    fn every_kind_has_one_name_on_the_wire() {
        let schema = serde_json::to_value(schemars::schema_for!(FixPlanKind)).unwrap();
        let published = schema["enum"].as_array().unwrap();
        let published: Vec<_> = published
            .iter()
            .map(|name| name.as_str().unwrap())
            .collect();
        assert_eq!(published, KINDS.map(FixPlanKind::as_str));
        for kind in KINDS {
            assert_eq!(serde_json::to_value(kind).unwrap(), kind.as_str());
        }
    }

    #[test]
    fn a_rule_can_ask_for_every_kind_that_it_can_carry() {
        let fields = |kind: FixPlanKind| match kind {
            FixPlanKind::ChooseKwargEnum => serde_json::json!({"kwarg": "a", "choices": ["1"]}),
            FixPlanKind::ReplaceCallArgs => serde_json::json!({"slots": []}),
            FixPlanKind::InsertStatementBefore => serde_json::json!({"template": "a"}),
            FixPlanKind::InjectBindingArg => {
                serde_json::json!({"targetKwarg": "a", "targetMode": "receiverCtor"})
            }
            FixPlanKind::ChainReceiverMethod => serde_json::json!({"mode": "stackToMelt"}),
            FixPlanKind::RewriteCallTarget => serde_json::json!({"mode": "iv2sls"}),
            FixPlanKind::RefactorBrief => serde_json::json!({"contract": "a"}),
            _ => serde_json::json!({}),
        };
        for kind in KINDS {
            let mut words = kind.as_str().split('-');
            let mut tag = words.next().unwrap().to_owned();
            for word in words {
                tag.push_str(&word[..1].to_uppercase());
                tag.push_str(&word[1..]);
            }
            let mut spec = fields(kind);
            spec["kind"] = tag.into();
            let spec: Result<FixPlanSpec, _> = serde_json::from_value(spec);
            if kind == FixPlanKind::AddProjectDependency {
                assert!(spec.is_err(), "a package check makes this plan, not a rule");
            } else {
                assert_eq!(spec.unwrap().kind(), kind);
            }
        }
    }
}
