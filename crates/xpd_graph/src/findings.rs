//! Findings shared by graph analyses and workspace rule adapters.

use serde::{Deserialize, Serialize};
use xpd_wire::RuleId;

/// A file or a one-based line within it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FindingPlace {
    pub path: String,
    pub line: Option<usize>,
}

impl FindingPlace {
    pub fn file(path: &str) -> Self {
        Self {
            path: path.to_owned(),
            line: None,
        }
    }

    pub fn line(path: &str, line: usize) -> Self {
        Self {
            line: Some(line),
            ..Self::file(path)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FindingKind {
    ImportCycle,
    PackageCycle,
    BypassedPackageFacade,
    Unreferenced,
    DefaultArgument,
    OrphanedModule,
    SingleUseModule,
    SingleUseWrapper,
    SingleUseHelper,
    DualSurfaceForwarder,
    DuplicateDefinition,
    InlineProjectHelper,
    InlineExportedExpression,
    PrivateImportReexport,
    IntraPackagePrivateImport,
    CollidingExport,
    UnreadInitParam,
    DottedSymbolAlias,
    ReexportCompatModule,
}

impl FindingKind {
    pub fn rule_name(&self) -> &'static str {
        match self {
            Self::Unreferenced => "unreferenced",
            Self::ImportCycle => "import-cycle",
            Self::PackageCycle => "package-cycle",
            Self::BypassedPackageFacade => "bypassed-package-facade",
            Self::DefaultArgument => "default-argument",
            Self::OrphanedModule => "orphaned-module",
            Self::SingleUseModule => "single-use-module",
            Self::SingleUseWrapper => "single-use-wrapper",
            Self::SingleUseHelper => "single-use-helper",
            Self::DualSurfaceForwarder => "dual-surface-forwarder",
            Self::DuplicateDefinition => "duplicate-definition",
            Self::InlineProjectHelper => "inline-project-helper",
            Self::InlineExportedExpression => "inline-exported-expression",
            Self::PrivateImportReexport => "private-import-reexport",
            Self::IntraPackagePrivateImport => "intra-package-private-import",
            Self::CollidingExport => "colliding-export",
            Self::UnreadInitParam => "unread-init-param",
            Self::DottedSymbolAlias => "dotted-symbol-alias",
            Self::ReexportCompatModule => "reexport-compat-module",
        }
    }

    pub fn rule_id(&self) -> RuleId {
        RuleId::qualified("untangle", self.rule_name())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphFinding {
    pub kind: FindingKind,
    pub places: Vec<FindingPlace>,
    pub evidence: String,
    pub symbol: Option<String>,
}

/// The public path and binding encoded for each name in a private import statement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Promotion {
    pub name: String,
    pub bound: String,
    pub package: String,
    pub public: String,
}
