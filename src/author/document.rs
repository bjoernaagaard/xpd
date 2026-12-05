//! The documents `xpd rules new` writes: rules, test cases, utilities and the Markdown of a rule, each checked
//! as ast-grep and xpd read it.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use anyhow::{Context, Result, bail, ensure};
use ast_grep_config::{DeserializeEnv, GlobalRules, SerializableGlobalRule, SerializableRule};
use ast_grep_core::matcher::Pattern;
use ast_grep_language::SupportLang;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::fix_safety::Applicability;
use crate::rule::{Origin, Rule, pack_setting};
use crate::rule_id::RuleId;
use crate::severity::Severity;

/// The name of a rule or utility, which is also its file name: lowercase ASCII letters, digits,
/// `-` and `_`, starting with a letter or digit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Name(String);

impl FromStr for Name {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        let mut chars = text.chars();
        ensure!(
            chars
                .next()
                .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                && chars
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'),
            "{text:?} is not a name: use lowercase letters, digits, - and _, starting with a letter or digit"
        );
        Ok(Self(text.to_owned()))
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Checks a pack's module, the name its library is imported by, such as `category_encoders`.
pub(super) fn module(text: &str) -> Result<String> {
    ensure!(
        crate::pack_names::is_module_name(text),
        "{text:?} is not a module name, such as pandas or category_encoders"
    );
    Ok(text.to_owned())
}

pub(super) fn non_empty(text: &str, what: &str) -> Result<()> {
    ensure!(!text.trim().is_empty(), "{what} is empty");
    Ok(())
}

/// Checks that `pattern` parses as one piece of `language` code, as `ast-grep run` reads it.
pub(super) fn check_pattern(pattern: &str, language: SupportLang) -> Result<()> {
    non_empty(pattern, "the pattern")?;
    let parsed = Pattern::try_new(pattern, language)
        .with_context(|| format!("{pattern:?} is not a {language} pattern"))?;
    ensure!(
        !parsed.has_error(),
        "{pattern:?} does not parse as {language} code"
    );
    Ok(())
}

/// An ast-grep rule written as YAML on the command line, such as `{kind: call}`.
pub(super) fn yaml_rule(text: &str) -> Result<Value> {
    let rule: Value =
        ast_grep_config::from_str(text).with_context(|| format!("{text:?} is not YAML"))?;
    serde_json::from_value::<SerializableRule>(rule.clone())
        .with_context(|| format!("{text:?} is not an ast-grep rule"))?;
    Ok(rule)
}

/// The `VAR=RULE` values of `--holds` or `--unless-holds`.
pub(super) fn conditions(values: &[String], flag: &str) -> Result<BTreeMap<String, Value>> {
    values
        .iter()
        .map(|value| {
            let (variable, rule) = value
                .split_once('=')
                .with_context(|| format!("{flag} takes VAR=RULE, not {value:?}"))?;
            let variable = variable.trim_start_matches('$');
            Ok((
                variable.to_owned(),
                yaml_rule(rule).with_context(|| format!("{flag} {variable}"))?,
            ))
        })
        .collect()
}

/// A new rule, as the user chose it.
#[derive(Debug)]
pub(super) struct RuleDoc {
    pub(super) id: RuleId,
    pub(super) language: SupportLang,
    pub(super) language_name: &'static str,
    pub(super) severity: Severity,
    pub(super) message: String,
    pub(super) note: Option<String>,
    pub(super) pattern: String,
    /// The fix and how safe it is.
    pub(super) fix: Option<(String, Applicability)>,
    pub(super) since: Option<String>,
    pub(super) until: Option<String>,
    pub(super) holds: BTreeMap<String, Value>,
    pub(super) unless_holds: BTreeMap<String, Value>,
    pub(super) unless_imported: Option<Value>,
    pub(super) public_id: Option<String>,
    pub(super) allow_unfiltered: bool,
}

/// A rule document in the order a person writes one.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RuleYaml<'a> {
    id: String,
    language: &'a str,
    severity: &'a str,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<&'a str>,
    rule: PatternRule<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fix: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    metadata: Option<MetadataYaml<'a>>,
}

#[derive(Serialize)]
struct PatternRule<'a> {
    pattern: &'a str,
}

/// xpd's settings in a rule's `metadata`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MetadataYaml<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    public_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fix: Option<Applicability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    since: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    until: Option<&'a str>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    holds: &'a BTreeMap<String, Value>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    unless_holds: &'a BTreeMap<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unless_imported: Option<&'a Value>,
}

/// Whether `checked_yaml` should also verify `xpd doctor` banned-API overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DoctorCheck {
    Check,
    Skip,
}

impl RuleDoc {
    fn yaml(&self, metadata: Option<MetadataYaml<'_>>) -> Result<String> {
        let document = RuleYaml {
            id: self.id.to_string(),
            language: self.language_name,
            severity: self.severity.as_str(),
            message: &self.message,
            note: self.note.as_deref(),
            rule: PatternRule {
                pattern: &self.pattern,
            },
            fix: self.fix.as_ref().map(|(fix, _)| fix.as_str()),
            metadata,
        };
        Ok(serde_saphyr::to_string(&document)?)
    }

    /// The rule file's text and compiled rule, after checking it as `ast-grep scan` and `xpd check`
    /// read it, verifying prefilter tokens, and checking `xpd doctor` overlap when requested.
    pub(super) fn checked_yaml(
        &self,
        utils: &GlobalRules,
        doctor_check: DoctorCheck,
    ) -> Result<(String, Rule)> {
        let metadata = MetadataYaml {
            public_id: self.public_id.as_deref(),
            fix: self.fix.as_ref().map(|(_, safety)| *safety),
            since: self.since.as_deref(),
            until: self.until.as_deref(),
            holds: &self.holds,
            unless_holds: &self.unless_holds,
            unless_imported: self.unless_imported.as_ref(),
        };
        let value = serde_json::to_value(&metadata)?;
        let fields = value.as_object().context("metadata is a mapping")?;
        ensure!(
            self.id.pack().is_some() || pack_setting(fields).is_none(),
            "--since, --until, --holds, --unless-holds and --unless-imported are about a \
             library's Python code, so they need a --pack"
        );
        if let Some(public_id) = &self.public_id {
            check_public_id(public_id, &self.id)?;
        }
        check_pattern(&self.pattern, self.language)?;
        let text = self.yaml((!fields.is_empty()).then_some(metadata))?;
        let mut configs = ast_grep_config::from_yaml_string::<SupportLang>(&text, utils)
            .context("ast-grep does not read the new rule")?;
        ensure!(configs.len() == 1, "the new rule is not one document");
        let config = configs.pop().context("the new rule is empty")?;
        ensure!(
            config.id == self.id.to_string() && config.language == self.language,
            "the new rule does not keep its id and language"
        );
        let origin = if self.id.pack().is_some() {
            Origin::LocalPack
        } else {
            Origin::Structural
        };
        let rule = Rule::new(
            config,
            origin,
            self.id.pack(),
            self.id.to_string().into(),
            1,
        )
        .context("xpd does not read the new rule")?;
        if let (Some(since), Some(until)) = (&rule.since, &rule.until) {
            ensure!(
                since < until,
                "--since {since} is not before --until {until}"
            );
        }
        if self.language == SupportLang::Python && !self.allow_unfiltered {
            check_prefilter(&text)?;
        }
        if doctor_check == DoctorCheck::Check && self.language == SupportLang::Python {
            check_doctor_probes(&rule)?;
        }
        Ok((text, rule))
    }

    /// The Markdown that explains the rule, in the form of xpd's own rule pages: the message,
    /// the note, then what the rule reports and how to fix it.
    pub(super) fn markdown(&self) -> String {
        let language = self.language_name;
        let versions = match (&self.since, &self.until) {
            (Some(since), Some(until)) => Some(format!("from {since}, and before {until}")),
            (Some(since), None) => Some(format!("from {since}")),
            (None, Some(until)) => Some(format!("before {until}")),
            (None, None) => None,
        };
        let fix = self.fix.as_ref().map(|(fix, safety)| {
            let command = match *safety {
                Applicability::Safe => "`xpd check --fix`",
                Applicability::Unsafe => "`xpd check --fix --unsafe-fixes`",
            };
            format!(
                "## How to fix it\n\n{command} applies the {safety} fix of this rule, which writes the code below.\n\n```{language}\n{fix}\n```"
            )
        });
        let paragraphs = [
            Some(self.message.clone()),
            self.note.clone(),
            Some(format!(
                "## What the rule reports\n\nThe rule reports code that matches this pattern.\n\n```{language}\n{}\n```",
                self.pattern
            )),
            (versions.zip(self.id.pack()))
                .map(|(versions, pack)| format!("It applies to {pack} {versions}.")),
            fix,
        ];
        let mut text = paragraphs
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n\n");
        text.push('\n');
        text
    }
}

/// A public id names the rule's pack as its own id does, so its issues stay in the pack.
fn check_public_id(public_id: &str, id: &RuleId) -> Result<()> {
    let public = RuleId::parse(public_id);
    public.name().parse::<Name>()?;
    ensure!(
        public.pack() == id.pack(),
        "--public-id {public_id} must name the rule's pack as its id {id} does"
    );
    ensure!(public != *id, "--public-id is the rule's own id");
    Ok(())
}

/// A test case with no code yet, which a person fills with the code the rule must report and
/// the code it must leave alone.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TestCase {
    id: String,
    valid: Vec<String>,
    invalid: Vec<String>,
}

/// Default adversarial Python `valid:` snippets covering common false-positive shapes.
const ADVERSARIAL_PYTHON_VALID: &[&str] = &[
    "def stub_signature(value: int) -> str: ...",
    "try:\n    result = primary_call()\nexcept KeyError:\n    result = fallback_call()",
    "if flag:\n    branch_a()\nelse:\n    branch_b()",
    "def stateful_helper(state: list[int], item: int) -> None:\n    state.append(item)",
];

fn check_prefilter(yaml_text: &str) -> Result<()> {
    let doc: Value = ast_grep_config::from_str(yaml_text)
        .context("cannot parse rule YAML for prefilter check")?;
    let groups = crate::pack_prefilter::extract_doc_groups(&doc, &BTreeMap::new());
    ensure!(
        !groups.is_empty(),
        "prefilter: rule pattern extracts no literal tokens; add a selective symbol or pass --allow-unfiltered"
    );
    let all_generic = groups.iter().all(|group| {
        group
            .iter()
            .all(|token| crate::pack_prefilter::is_generic_token(token))
    });
    if all_generic {
        let tokens: Vec<&str> = groups
            .iter()
            .flat_map(|g| g.iter().map(String::as_str))
            .collect();
        bail!(
            "prefilter: rule pattern extracts only generic tokens ({}); add a selective symbol or pass --allow-unfiltered",
            tokens.join(", ")
        );
    }
    Ok(())
}

fn check_doctor_probes(rule: &Rule) -> Result<()> {
    for probe in crate::doctor::spec::doctor_banned_api_probes() {
        let root = crate::syntax::parse_as(probe.source, SupportLang::Python);
        let matched = root
            .root()
            .find_all(&rule.config.matcher)
            .any(|m| m.start_pos().line() + 1 == probe.target_line);
        if !matched {
            continue;
        }
        let leaf = probe.api.rsplit('.').next().unwrap_or(probe.api);
        let control_source = probe.source.replace(leaf, "__xpd_control_probe__");
        let control_root = crate::syntax::parse_as(&control_source, SupportLang::Python);
        let matches_control = control_root
            .root()
            .find_all(&rule.config.matcher)
            .any(|m| m.start_pos().line() + 1 == probe.target_line);
        if !matches_control {
            bail!(
                "xpd doctor already enforces `{}` ({}); rely on xpd doctor instead of duplicating it as an xpd rule",
                probe.api,
                probe.reason
            );
        }
    }
    Ok(())
}

pub(super) fn empty_test(
    id: &str,
    language: SupportLang,
    candidate: Option<(&Rule, bool)>,
) -> Result<String> {
    let valid = if language == SupportLang::Python {
        if let Some((rule, allow_unfiltered)) = candidate {
            let matched = ADVERSARIAL_PYTHON_VALID.iter().find(|snippet| {
                let root = crate::syntax::parse_as(snippet, SupportLang::Python);
                root.root().find(&rule.config.matcher).is_some()
            });
            if let Some(snippet) = matched {
                ensure!(
                    allow_unfiltered,
                    "the new rule matches adversarial valid placeholder {snippet:?}; tighten --pattern or pass --allow-unfiltered"
                );
                Vec::new()
            } else {
                ADVERSARIAL_PYTHON_VALID
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect()
            }
        } else {
            ADVERSARIAL_PYTHON_VALID
                .iter()
                .map(|s| (*s).to_owned())
                .collect()
        }
    } else {
        Vec::new()
    };
    let expected_valid_len = valid.len();
    let text = serde_saphyr::to_string(&TestCase {
        id: id.to_owned(),
        valid,
        invalid: Vec::new(),
    })?;
    let read: TestCase =
        ast_grep_config::from_str(&text).context("the test case does not parse")?;
    ensure!(
        read.id == id && read.valid.len() == expected_valid_len && read.invalid.is_empty(),
        "the test case does not keep its id and valid placeholders"
    );
    Ok(text)
}

/// A global utility.
#[derive(Serialize)]
struct UtilYaml<'a> {
    id: &'a str,
    language: &'a str,
    rule: PatternRule<'a>,
}

/// The utility file's text, after checking that ast-grep compiles it with the project's other
/// utilities, given as the text of each file.
pub(super) fn checked_util(
    name: &Name,
    language: SupportLang,
    language_name: &str,
    pattern: &str,
    others: &[(String, String)],
) -> Result<String> {
    check_pattern(pattern, language)?;
    let text = serde_saphyr::to_string(&UtilYaml {
        id: &name.0,
        language: language_name,
        rule: PatternRule { pattern },
    })?;
    let mut utils = Vec::new();
    for (path, other) in others {
        let util: SerializableGlobalRule<SupportLang> =
            ast_grep_config::from_str(other).with_context(|| format!("{path} does not parse"))?;
        utils.push(util);
    }
    utils.push(ast_grep_config::from_str(&text).context("the new utility does not parse")?);
    DeserializeEnv::parse_global_utils(utils).context("ast-grep does not compile the utilities")?;
    Ok(text)
}
