//! Fallback execution for project rules that need the tree-sitter matcher.

use std::path::Path;

use anyhow::{Result, ensure};
use ast_grep_config::{
    CombinedScan, DeserializeEnv, RuleConfig, SerializableGlobalRule, Severity, from_multiple,
    from_yaml_string,
};
use ast_grep_language::{Language, LanguageExt, SupportLang};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreeSitterLanguage(SupportLang);

impl TreeSitterLanguage {
    pub fn from_path(path: &Path) -> Option<Self> {
        SupportLang::from_path(path).map(Self)
    }

    pub fn from_name(name: &str) -> Option<Self> {
        name.parse().ok().map(Self)
    }

    pub fn is_python(self) -> bool {
        self.0 == SupportLang::Python
    }
}

/// Byte ranges are zero-based and half-open. Lines and character columns are one-based.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeSitterMatch {
    pub rule_id: String,
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_line: usize,
    pub start_col: usize,
    pub end_line: usize,
    pub end_col: usize,
    pub text: String,
    /// The first fix when its edit covers exactly the matched byte range.
    pub replacement: Option<String>,
}

/// A set is scoped to one grammar so node kinds always refer to the parsed language.
pub struct TreeSitterRuleSet {
    language: TreeSitterLanguage,
    rules: Vec<RuleConfig<SupportLang>>,
}

impl TreeSitterRuleSet {
    pub fn from_yaml(yaml: &str) -> Result<Self> {
        Self::compile(&[yaml], &[])
    }

    /// Each input may contain a stream of YAML documents. Callers select fallback rules.
    pub fn compile(documents: &[&str], utilities: &[&str]) -> Result<Self> {
        let mut sets = Self::compile_by_language(documents, utilities)?;
        ensure!(
            sets.len() <= 1,
            "Use compile_by_language for mixed-language rule documents"
        );
        sets.pop()
            .ok_or_else(|| anyhow::anyhow!("Expected at least one rule document"))
    }

    /// Compile mixed project rule files once, with a separate scanner for each grammar.
    pub fn compile_by_language(documents: &[&str], utilities: &[&str]) -> Result<Vec<Self>> {
        let mut utils = Vec::new();
        for yaml in utilities {
            utils.extend(from_multiple::<SerializableGlobalRule<SupportLang>>(yaml)?);
        }
        let globals = DeserializeEnv::parse_global_utils(utils)?;
        let mut sets = Vec::<Self>::new();
        for yaml in documents {
            for rule in from_yaml_string::<SupportLang>(yaml, &globals)? {
                let language = TreeSitterLanguage(rule.language);
                let set = if let Some(set) = sets.iter_mut().find(|set| set.language == language) {
                    set
                } else {
                    sets.push_mut(Self {
                        language,
                        rules: Vec::new(),
                    })
                };
                if rule.severity != Severity::Off {
                    set.rules.push(rule);
                }
            }
        }
        Ok(sets)
    }

    pub fn language(&self) -> TreeSitterLanguage {
        self.language
    }

    pub fn scan(&self, source: &str) -> Vec<TreeSitterMatch> {
        let parsed = self.language.0.ast_grep(source);
        let scan = CombinedScan::new(self.rules.iter().collect());
        let mut hits = Vec::new();
        for (rule, matches) in scan.scan(&parsed, false).matches {
            for found in matches {
                let start = found.start_pos();
                let end = found.end_pos();
                let range = found.range();
                let replacement = rule.fixer.first().and_then(|fixer| {
                    let edit = found.make_edit(&rule.matcher, fixer);
                    (edit.position == range.start && edit.deleted_length == range.len())
                        .then(|| String::from_utf8(edit.inserted_text).expect("a fix writes text"))
                });
                hits.push(TreeSitterMatch {
                    rule_id: rule.id.clone(),
                    start_byte: range.start,
                    end_byte: range.end,
                    start_line: start.line() + 1,
                    start_col: start.column(&found) + 1,
                    end_line: end.line() + 1,
                    end_col: end.column(&found) + 1,
                    text: found.text().into_owned(),
                    replacement,
                });
            }
        }
        hits.sort_by(|a, b| {
            (a.start_byte, a.end_byte, &a.rule_id).cmp(&(b.start_byte, b.end_byte, &b.rule_id))
        });
        hits
    }
}
