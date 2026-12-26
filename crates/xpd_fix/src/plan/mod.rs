//! Fixes that need an answer first.
//!
//! A [`FixPlan`] asks for what a fixer cannot know. Somebody fills its holes in a
//! [`PlanAnswer`], and the fixer then makes the fix. A plan that deletes code has a
//! `confirm_delete` hole, and [`PlanItem::confirm`] is the only source of a [`Confirm`].

mod answer;
mod ask;
mod evidence;
mod spec;

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub use answer::has_import;
pub use evidence::replace_target;
pub use spec::{
    ArgSlotSpec, BindingTargetMode, ChainMethodMode, EvidenceKind, FixPlanKind, FixPlanSpec,
    ReplaceTarget, RewriteTargetMode, SchemaTargetMode,
};

const CONFIRM_DELETE: &str = "confirm_delete";

/// Typed input slot required before a [`PlanItem`] can execute deterministically.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HoleSpec {
    pub name: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub choices: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
}

impl HoleSpec {
    /// A hole for a value of `kind`, such as `python-expr`, `identifier` or `boolean`.
    pub fn new(name: &str, kind: &str) -> Self {
        Self {
            name: name.to_owned(),
            kind: kind.to_owned(),
            choices: Vec::new(),
            default: None,
        }
    }

    /// A hole for one of `choices`.
    pub fn choice(name: &str, choices: impl IntoIterator<Item = String>) -> Self {
        Self {
            choices: choices.into_iter().collect(),
            ..Self::new(name, "enum")
        }
    }

    #[must_use]
    pub fn or(self, default: impl Into<Value>) -> Self {
        Self {
            default: Some(default.into()),
            ..self
        }
    }
}

/// The questions of a fixer about one finding.
#[derive(Debug, Clone, PartialEq)]
pub struct FixPlan {
    pub kind: FixPlanKind,
    pub holes: Vec<HoleSpec>,
    /// What the fixer knows about the code around the finding.
    pub evidence: Value,
    /// Answers that are likely right.
    pub candidates: Vec<Value>,
}

impl FixPlan {
    /// A plan that deletes code once somebody confirms it.
    pub fn deletion(kind: FixPlanKind, evidence: Value) -> Self {
        Self {
            kind,
            holes: vec![HoleSpec::new(CONFIRM_DELETE, "boolean")],
            evidence,
            candidates: vec![json!({ (CONFIRM_DELETE): true })],
        }
    }

    /// This plan for the finding at `site`.
    pub fn at(self, site: PlanSite) -> PlanItem {
        let PlanSite {
            rule,
            file,
            file_sha256,
            line,
            column,
            range,
            message,
        } = site;
        PlanItem {
            plan_id: plan_id_for(&rule, &file, &range),
            kind: self.kind.as_str(),
            rule,
            file,
            file_sha256,
            line,
            column,
            range,
            message,
            holes: self.holes,
            evidence: self.evidence,
            candidates: self.candidates,
        }
    }
}

/// The finding that a plan is for.
#[derive(Debug, Clone)]
pub struct PlanSite {
    pub rule: String,
    pub file: PathBuf,
    pub file_sha256: String,
    pub line: usize,
    pub column: usize,
    pub range: Range<usize>,
    pub message: String,
}

/// One typed-hole fix plan emitted by `xpd check --plan`.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct PlanItem {
    pub plan_id: String,
    pub kind: &'static str,
    pub rule: String,
    pub file: PathBuf,
    pub file_sha256: String,
    pub line: usize,
    pub column: usize,
    pub range: Range<usize>,
    pub message: String,
    pub holes: Vec<HoleSpec>,
    pub evidence: Value,
    pub candidates: Vec<Value>,
}

impl PlanItem {
    /// The permission to delete code that `answer` gives.
    pub fn confirm(&self, answer: &PlanAnswer) -> Option<Confirm> {
        let confirmed = answer.params.get(CONFIRM_DELETE).and_then(Value::as_bool);
        (answer.plan_id == self.plan_id && confirmed == Some(true)).then(|| Confirm {
            plan_id: self.plan_id.clone(),
        })
    }
}

/// Proof that somebody answered a plan with `confirm_delete: true`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirm {
    plan_id: String,
}

impl Confirm {
    pub fn plan_id(&self) -> &str {
        &self.plan_id
    }
}

/// Collection of plans emitted for a project scan.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PlanBundle {
    pub root: PathBuf,
    pub total_plans: usize,
    pub plans: Vec<PlanItem>,
}

/// One typed answer filling the holes of a [`PlanItem`].
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct PlanAnswer {
    pub plan_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_sha256: Option<String>,
    pub params: BTreeMap<String, Value>,
}

/// An answer that lacks the text for a hole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingAnswer {
    hole: String,
    plan_id: String,
}

impl fmt::Display for MissingAnswer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "missing string parameter `{}` for plan `{}`",
            self.hole, self.plan_id
        )
    }
}

impl std::error::Error for MissingAnswer {}

impl PlanAnswer {
    /// The text that the answer gives for `hole`.
    pub fn text(&self, hole: &str) -> Result<&str, MissingAnswer> {
        let text = self.params.get(hole).and_then(Value::as_str);
        text.ok_or_else(|| MissingAnswer {
            hole: hole.to_owned(),
            plan_id: self.plan_id.clone(),
        })
    }
}

/// Batched answers submitted to `xpd check --apply-plan`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AnswerBundle {
    pub answers: Vec<PlanAnswer>,
}

/// Computes a deterministic lowercase hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    faster_hex::hex_string(&Sha256::digest(bytes))
}

/// Computes a stable 16-hex-character plan ID from rule, relative path, and match byte range.
pub fn plan_id_for(rule: &str, file: &Path, range: &Range<usize>) -> String {
    let key = format!("{rule}:{}:{}:{}", file.display(), range.start, range.end);
    sha256_hex(key.as_bytes())[..16].to_owned()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn deletion() -> PlanItem {
        FixPlan::deletion(FixPlanKind::DeleteUnreferencedDef, Value::Null).at(PlanSite {
            rule: "untangle/unreferenced".to_owned(),
            file: "a.py".into(),
            file_sha256: sha256_hex(b""),
            line: 1,
            column: 1,
            range: 0..3,
            message: String::new(),
        })
    }

    fn answer(plan_id: &str, confirm: Value) -> PlanAnswer {
        PlanAnswer {
            plan_id: plan_id.to_owned(),
            file_sha256: None,
            params: BTreeMap::from([(CONFIRM_DELETE.to_owned(), confirm)]),
        }
    }

    pub(crate) fn confirmed() -> Confirm {
        let plan = deletion();
        plan.confirm(&answer(&plan.plan_id, json!(true))).unwrap()
    }

    #[test]
    fn only_a_clear_answer_to_this_plan_confirms() {
        let plan = deletion();
        assert_eq!(confirmed().plan_id(), plan.plan_id);
        for value in [json!(false), json!("true"), json!(1), Value::Null] {
            assert_eq!(plan.confirm(&answer(&plan.plan_id, value)), None);
        }
        assert_eq!(plan.confirm(&answer("another", json!(true))), None);
    }

    #[test]
    fn a_plan_asks_before_it_deletes() {
        let plan = serde_json::to_value(deletion()).unwrap();
        assert_eq!(
            plan["holes"],
            json!([{ "name": "confirm_delete", "kind": "boolean" }])
        );
        assert_eq!(plan["candidates"], json!([{ "confirm_delete": true }]));
        assert_eq!(plan["kind"], "delete-unreferenced-def");
    }

    #[test]
    fn a_missing_answer_names_its_hole() {
        let missing = answer("p", json!(true)).text("value").unwrap_err();
        assert_eq!(
            missing.to_string(),
            "missing string parameter `value` for plan `p`"
        );
    }
}
