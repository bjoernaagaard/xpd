//! One lint rule: an ast-grep rule, plus the settings xpd reads from its `metadata`.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use ast_grep_config::{RuleConfig, SerializableRule};
use ast_grep_core::NodeMatch;
use ast_grep_core::tree_sitter::StrDoc;
use ast_grep_language::SupportLang;
use globset::{Glob, GlobBuilder, GlobSet, GlobSetBuilder};
use serde::Deserialize;
use xpd_rule_ir::DocumentId;

use crate::arrays;
use crate::fix_safety::Applicability;
use crate::frames;
use crate::imports;
use crate::names::{self, Library, Shape};
use crate::rule_id::RuleId;
use crate::severity::Severity;
use crate::style::{Mark, Style};
use crate::syntax::Root;
use crate::version::Version;

/// Where a rule document comes from, which decides how its `metadata` is read and whether
/// xpd's Python checks run on its matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    /// A pack that ships with xpd. A rule with a fix must say how safe the fix is.
    Embedded,
    /// A pack that the project's `xpd.yml` names. A fix that does not say how safe it is
    /// counts as unsafe.
    LocalPack,
    /// A rule file of the project that no pack holds. It is a plain ast-grep rule: xpd reports
    /// each match and runs none of its Python checks on it. A fix that does not say how safe
    /// it is counts as unsafe, so `--fix` alone never applies it.
    Structural,
}

impl Origin {
    fn fix_policy(self) -> FixPolicy {
        match self {
            Self::Embedded => FixPolicy::ExplicitSingle,
            Self::LocalPack | Self::Structural => FixPolicy::FirstWithUnsafeDefault,
        }
    }
}

#[derive(Clone, Copy)]
enum FixPolicy {
    ExplicitSingle,
    FirstWithUnsafeDefault,
}

impl FixPolicy {
    fn resolve(
        self,
        count: usize,
        declared: Option<Applicability>,
    ) -> Result<Option<Applicability>> {
        if count == 0 {
            ensure!(
                declared.is_none(),
                "metadata.fix is set, but the rule has no fix"
            );
            return Ok(None);
        }
        match self {
            Self::ExplicitSingle => {
                ensure!(
                    count == 1,
                    "a rule may have only one fix, and this one has {count}"
                );
                declared
                    .map(Some)
                    .context("a rule with a fix needs metadata.fix: safe or unsafe")
            }
            Self::FirstWithUnsafeDefault => Ok(Some(declared.unwrap_or(Applicability::Unsafe))),
        }
    }
}

macro_rules! metadata {
    ($($(#[$attr:meta])* $field:ident: $ty:ty $(=> $pack_key:literal)?,)*) => {
        #[derive(Default, Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Metadata {
            $($(#[$attr])* $(#[serde(rename = $pack_key)])? $field: $ty,)*
        }

        const PACK_SETTINGS: &[&str] = &[$($($pack_key,)?) *];
    };
}

metadata! {
    fix: Option<Applicability>,
    structural_fix: Option<crate::rewrite::StructuralFix> => "structuralFix",
    rewrite: Option<crate::rewrite::algebra::RewriteSpec> => "rewrite",
    fix_plan: Option<crate::fix_spec::FixPlanSpec> => "fixPlan",
    #[serde(default)]
    fix_imports: Vec<String> => "fixImports",
    /// Several documents can report under the same name while keeping distinct IDs in ast-grep.
    public_id: Option<String>,
    since: Option<Version> => "since",
    until: Option<Version> => "until",
    /// The captured variable must hold a value of the rule's shape.
    #[serde(default)]
    holds: BTreeMap<String, SerializableRule> => "holds",
    /// Drops a match when the same proof as `holds` succeeds.
    #[serde(default)]
    unless_holds: BTreeMap<String, SerializableRule> => "unlessHolds",
    /// Drops matches when an imported module contains the given shape.
    unless_imported: Option<SerializableRule> => "unlessImported",
    style: Option<Mark>,
    /// The captured variable must hold a pandas frame at the start of the statement.
    #[serde(default)]
    frame: BTreeMap<String, frames::Role> => "frame",
    /// Drops a match when every variable in `unlessFrame` satisfies its frame proof.
    #[serde(default)]
    unless_frame: BTreeMap<String, frames::Role> => "unlessFrame",
    /// The captured variable must satisfy `NumPy` array facts proven from the file.
    #[serde(default)]
    array: BTreeMap<String, arrays::ArrayReq> => "array",
    /// Drops a match when every variable in `unlessArray` satisfies its static array proof.
    #[serde(default)]
    unless_array: BTreeMap<String, arrays::ArrayReq> => "unlessArray",
    /// Rule relies on IEEE-754 float reassociation or finiteness under `[tool.xpd] safe-numeric`.
    #[serde(default)]
    safe_numeric: bool => "safeNumeric",
    /// The minimum number of top-level frame statements for the rule to match a script.
    frame_script: Option<usize> => "frameScript",
    /// Drops a matched join call when both of its keys are proven unique.
    #[serde(default)]
    unless_keys_proven: bool => "unlessKeysProven",
    /// Rule matching and diagnostic emission are owned by a Rust analyzer instead of ast-grep.
    #[serde(default)]
    rust_analyzer: bool => "rustAnalyzer",
    /// Rule fix is executed by the workspace codemod driver (`xpd check --fix` / `--unsafe-fixes`).
    #[serde(default)]
    workspace_fix: bool => "workspaceFix",
}

pub(crate) fn pack_setting(
    fields: &serde_json::Map<String, serde_json::Value>,
) -> Option<&'static str> {
    PACK_SETTINGS
        .iter()
        .copied()
        .find(|key| fields.contains_key(*key))
}

impl Metadata {
    /// Reads the `metadata` of a rule document from `origin`. A structural rule may hold any
    /// metadata, as ast-grep allows, and xpd reads `fix` and `publicId` from it.
    fn read(config: &RuleConfig<SupportLang>, origin: Origin) -> Result<Self> {
        let Some(metadata) = &config.metadata else {
            return Ok(Self::default());
        };
        let mut value = serde_json::to_value(metadata)?;
        if origin == Origin::Structural {
            let fields = value.as_object_mut().context("metadata is a mapping")?;
            if let Some(setting) = pack_setting(fields) {
                bail!(
                    "metadata.{setting} works only in a rule of a pack. Name the rule's folder under ruleDirs of a pack in xpd.yml"
                );
            }
            fields.retain(|key, _| matches!(key.as_str(), "fix" | "publicId"));
        }
        serde_json::from_value(value).context(
            "metadata may hold fix: safe or unsafe, publicId: <name>, since: \"<version>\", until: \"<version>\", holds: { <VARIABLE>: <rule> }, unlessHolds: { <VARIABLE>: <rule> }, unlessImported: <rule>, style: house, frame: { <VARIABLE>: any, parameter, frame, pandas, vector or owned }, unlessFrame: { <VARIABLE>: <role> }, array: { <VARIABLE>: { ... } }, safeNumeric: true and frameScript: <count>",
        )
    }
}

/// Conservative per-node dispatch filter for Python rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NodeDispatchRef {
    Any,
    Call(&'static [&'static str]),
    CallOrAliasedFrom {
        names: &'static [&'static str],
        module: &'static str,
    },
    Attr(&'static [&'static str]),
    AttrParentAttr(&'static [&'static str]),
    AttrObjectModule(&'static str),
    AttrOrFromImport {
        names: &'static [&'static str],
        module: &'static str,
    },
    Kwarg(&'static [&'static str]),
    DottedName(&'static [&'static str]),
    Ident(&'static [&'static str]),
}

/// Shared per-file static proof caches reused across all rules matching a single parsed file.
pub(crate) struct RetainContext<'a, 'r> {
    pub(crate) frames: &'a std::cell::OnceCell<frames::Frames<'r>>,
    pub(crate) arrays: &'a std::cell::OnceCell<arrays::Arrays<'r>>,
    pub(crate) keys: &'a std::cell::OnceCell<crate::key_guarantees::KeyGuarantees<'r>>,
}

/// One rule document of a pack.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent rule capability flags"
)]
pub(crate) struct Rule {
    pub(crate) id: RuleId,
    pub(crate) declared_id: RuleId,
    /// ast-grep uses the public name to match suppression comments across variants.
    pub(crate) config: RuleConfig<SupportLang>,
    /// `None` when the rule has no fix.
    pub(crate) fix: Option<Applicability>,
    pub(crate) structural_fix: Option<crate::rewrite::StructuralFix>,
    pub(crate) rewrite: Option<crate::rewrite::algebra::RewriteSpec>,
    pub(crate) fix_plan: Option<crate::fix_spec::FixPlanSpec>,
    pub(crate) fix_imports: Vec<String>,
    /// The first library version the rule applies to.
    pub(crate) since: Option<Version>,
    /// The first library version the rule no longer applies to. A rule with `until` gives the
    /// advice for the older releases, and another document gives the advice from `until` on.
    pub(crate) until: Option<Version>,
    /// The rule's `files:` globs. When set, the rule runs only on a path that matches one.
    files: Option<GlobSet>,
    /// The rule's `ignores:` globs. The rule skips a path that matches one.
    ignores: Option<GlobSet>,
    /// Whether xpd's Python checks run on the rule's matches: the proof that an import alias
    /// still names its module, `holds`, `unlessHolds` and `unlessImported`. They read Python
    /// syntax, so they run only for a Python rule of a pack.
    python_checks: bool,
    /// From `metadata.holds`: each variable of the rule that must hold a value of a shape,
    /// which `names::holds` proves from the file. A match that does not bind the variable is
    /// kept, so a rule can match `px.bar(...).update_xaxes(...)` and `fig.update_xaxes(...)`
    /// in one `any`.
    holds: Vec<(String, Shape)>,
    /// The complement of `holds`, so fallback advice survives an unknown binding.
    unless_holds: Vec<(String, Shape)>,
    /// From `metadata.unlessImported`: a shape that silences the rule on a file when a module
    /// the file loads has it at module level, outside any branch or definition body.
    unless_imported: Option<Shape>,
    /// From `metadata.style`. `None` for a rule that is not about style.
    pub(crate) style: Option<Mark>,
    /// From `metadata.frame`: each variable of the rule that must name a pandas frame, which
    /// `frames::holds` proves from the file.
    frames: Vec<(String, frames::Role)>,
    /// Complement of `frames`, so a fallback rule stays silent when the safe variant matches.
    unless_frames: Vec<(String, frames::Role)>,
    /// From `metadata.array`: each variable of the rule that must satisfy static `NumPy` array
    /// proofs from `arrays::Arrays`.
    arrays: Vec<(String, arrays::ArrayReq)>,
    /// Complement of `arrays`, so a fallback rule stays silent when the safe variant matches.
    unless_arrays: Vec<(String, arrays::ArrayReq)>,
    /// From `metadata.frameScript`: the fewest frame statements at the top of a module that
    /// make it a script, which `frames::script_start` counts.
    frame_script: Option<usize>,
    /// From `metadata.unlessKeysProven`: the rule matches a join call, and a join whose two
    /// keys `key_guarantees` proves unique is left alone, because it cannot repeat a row.
    unless_keys_proven: bool,
    /// The document in the compiled program of [`crate::pack::Pack::linter`], or in the bundled
    /// one for a pack without it. `None` when ast-grep or Rust code finds the matches.
    pub(crate) compiled: Option<DocumentId>,
    /// Conservative CNF identifier groups required in source text for this rule to match.
    pub(crate) required_tokens: &'static [&'static [&'static str]],
    /// Conservative root-node callee or attribute dispatch filter for Python rules.
    pub(crate) node_dispatch: NodeDispatchRef,
    /// Whether a Rust analyzer owns matching instead of ast-grep scanning this rule's YAML shape.
    pub(crate) rust_analyzer: bool,
    /// Whether this rule is fixed by a workspace-level codemod.
    pub(crate) workspace_fix: bool,
    /// Whether this rule belongs to the `[tool.xpd] safe-numeric` real-float safe tier.
    pub(crate) safe_numeric: bool,
}

/// One entry of a rule's `files:` or `ignores:`, as ast-grep writes it.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum FileGlob {
    Pattern(String),
    #[serde(rename_all = "camelCase")]
    Config {
        glob: String,
        #[serde(default)]
        case_insensitive: bool,
    },
}

/// The globs of a rule's `files:` or `ignores:`, matched as ast-grep matches them. ast-grep
/// keeps the type of `globs` private, so this reads its serialized form.
fn glob_set(globs: &impl serde::Serialize) -> Result<GlobSet> {
    let globs: Vec<FileGlob> = serde_json::to_value(globs).and_then(serde_json::from_value)?;
    let mut builder = GlobSetBuilder::new();
    for glob in globs {
        builder.add(match glob {
            FileGlob::Pattern(pattern) => Glob::new(&pattern)?,
            FileGlob::Config {
                glob,
                case_insensitive,
            } => GlobBuilder::new(&glob)
                .case_insensitive(case_insensitive)
                .build()?,
        });
    }
    Ok(builder.build()?)
}

/// The variables of `metadata.frame` with their roles. Each must be a variable of the rule.
fn frame_roles(
    roles: BTreeMap<String, frames::Role>,
    config: &RuleConfig<SupportLang>,
    key: &str,
) -> Result<Vec<(String, frames::Role)>> {
    for variable in roles.keys() {
        ensure!(
            config.matcher.defined_vars().contains(variable.as_str()),
            "metadata.{key} names ${variable}, which the rule does not match"
        );
    }
    Ok(roles.into_iter().collect())
}

/// The variables of `metadata.array` with their static requirements. Each must be a variable of
/// the rule.
fn array_reqs(
    reqs: BTreeMap<String, arrays::ArrayReq>,
    config: &RuleConfig<SupportLang>,
    key: &str,
) -> Result<Vec<(String, arrays::ArrayReq)>> {
    for variable in reqs.keys() {
        ensure!(
            config.matcher.defined_vars().contains(variable.as_str()),
            "metadata.{key} names ${variable}, which the rule does not match"
        );
    }
    Ok(reqs.into_iter().collect())
}

/// Validates fix and Python-check metadata invariants for one parsed rule document.
fn validate_rule_metadata(
    metadata: &Metadata,
    config: &RuleConfig<SupportLang>,
    origin: Origin,
) -> Result<(Option<Applicability>, bool)> {
    ensure!(
        metadata.structural_fix.is_none()
            || (config.language == SupportLang::Python
                && config.fixer.is_empty()
                && metadata.rewrite.is_none()
                && metadata.fix.is_some()),
        "metadata.structuralFix requires a Python fix without a template"
    );
    ensure!(
        metadata.rewrite.is_none()
            || (config.language == SupportLang::Python
                && config.fixer.is_empty()
                && metadata.structural_fix.is_none()),
        "metadata.rewrite requires a Python rule without fix: or metadata.structuralFix"
    );
    ensure!(
        metadata.fix_plan.is_none() || config.language == SupportLang::Python,
        "metadata.fixPlan works only in Python rules"
    );
    let fix_count = config.fixer.len()
        + usize::from(metadata.structural_fix.is_some())
        + usize::from(metadata.rewrite.is_some())
        + usize::from(metadata.fix.is_some() && (metadata.rust_analyzer || metadata.workspace_fix));
    let fix = origin.fix_policy().resolve(fix_count, metadata.fix)?;
    let python_checks = origin != Origin::Structural && config.language == SupportLang::Python;
    ensure!(
        metadata.fix_imports.is_empty() || (python_checks && fix == Some(Applicability::Unsafe)),
        "metadata.fixImports needs an unsafe fix in a Python rule pack"
    );
    ensure!(
        !metadata.safe_numeric || (python_checks && fix == Some(Applicability::Safe)),
        "metadata.safeNumeric requires a safe Python pack rule"
    );
    ensure!(
        python_checks
            || (metadata.holds.is_empty()
                && metadata.unless_holds.is_empty()
                && metadata.unless_imported.is_none()
                && metadata.frame.is_empty()
                && metadata.unless_frame.is_empty()
                && metadata.array.is_empty()
                && metadata.unless_array.is_empty()
                && metadata.frame_script.is_none()
                && !metadata.unless_keys_proven),
        "metadata.holds, unlessHolds, unlessImported, frame, unlessFrame, array, frameScript and unlessKeysProven read Python code, and the rule's language is {}",
        config.language
    );
    Ok((fix, python_checks))
}

impl Rule {
    /// Document number `number`, from 1, of the rule file `source`. `pack` is the module of
    /// the pack that holds the file. Without one the rule is structural, and its package is
    /// the part of its name before a slash, or else `local`.
    ///
    /// A fix applies without asking, so an embedded rule with `fix:` must say how safe the fix
    /// is with `metadata.fix` and may have only one fix. A local rule's fix that does not say
    /// so is unsafe, and the first of several fixes is the one that applies.
    pub(crate) fn new(
        mut config: RuleConfig<SupportLang>,
        origin: Origin,
        pack: Option<&str>,
        source: PathBuf,
        number: usize,
    ) -> Result<Self> {
        let metadata = Metadata::read(&config, origin)?;
        let (fix, python_checks) = validate_rule_metadata(&metadata, &config, origin)?;
        let frames = frame_roles(metadata.frame, &config, "frame")?;
        let unless_frames = frame_roles(metadata.unless_frame, &config, "unlessFrame")?;
        let arrays = array_reqs(metadata.array, &config, "array")?;
        let unless_arrays = array_reqs(metadata.unless_array, &config, "unlessArray")?;
        let files = config.files.as_ref().map(glob_set).transpose()?;
        let ignores = config.ignores.as_ref().map(glob_set).transpose()?;
        let env = config.matcher.get_env(config.language);
        let shape = |rule: SerializableRule| -> Result<Shape> {
            let shape = env.deserialize_rule(rule)?;
            shape.verify_util()?;
            Ok(shape)
        };
        let held_shapes = |conditions: BTreeMap<String, SerializableRule>, key: &str| {
            conditions
                .into_iter()
                .map(|(variable, rule)| {
                    ensure!(
                        config.matcher.defined_vars().contains(variable.as_str()),
                        "metadata.{key} names ${variable}, which the rule does not match"
                    );
                    let shape =
                        shape(rule).with_context(|| format!("metadata.{key}.{variable}"))?;
                    Ok((variable, shape))
                })
                .collect::<Result<_>>()
        };
        let holds = held_shapes(metadata.holds, "holds")?;
        let unless_holds = held_shapes(metadata.unless_holds, "unlessHolds")?;
        let unless_imported =
            (metadata.unless_imported.map(shape).transpose()).context("metadata.unlessImported")?;
        let declared_id = RuleId::declared(&config.id, pack);
        let reported = metadata.public_id.as_deref().unwrap_or(&config.id);
        let id = RuleId::reported(reported, pack, source, number)?;
        config.id = id.to_string();
        Ok(Self {
            id,
            declared_id,
            config,
            fix,
            structural_fix: metadata.structural_fix,
            rewrite: metadata.rewrite,
            fix_plan: metadata.fix_plan,
            fix_imports: metadata.fix_imports,
            since: metadata.since,
            until: metadata.until,
            files,
            ignores,
            python_checks,
            holds,
            unless_holds,
            unless_imported,
            style: metadata.style,
            frames,
            unless_frames,
            arrays,
            unless_arrays,
            frame_script: metadata.frame_script,
            unless_keys_proven: metadata.unless_keys_proven,
            compiled: None,
            required_tokens: &[],
            node_dispatch: NodeDispatchRef::Any,
            rust_analyzer: metadata.rust_analyzer,
            workspace_fix: metadata.workspace_fix,
            safe_numeric: metadata.safe_numeric,
        })
    }

    pub(crate) fn source(&self) -> &Path {
        self.id
            .source()
            .expect("a compiled rule has a source document")
    }

    /// The severity that a run with the setting `style` reports the rule with.
    pub(crate) fn severity_under(&self, style: Style) -> Severity {
        style.severity(
            crate::severity::from_ast_grep(&self.config.severity),
            self.style,
        )
    }
}

impl Rule {
    /// Whether the rule's advice works on the `installed` version of its library.
    pub(crate) fn applies_to(&self, installed: &Version) -> bool {
        self.since.as_ref().is_none_or(|since| since <= installed)
            && self.until.as_ref().is_none_or(|until| installed < until)
    }

    /// Whether the rule's advice works on the newest version of its library.
    pub(crate) fn applies_to_newest(&self) -> bool {
        self.until.is_none()
    }
}

impl Rule {
    pub(crate) fn matches_tokens(&self, tokens: &HashSet<&str>) -> bool {
        self.required_tokens
            .iter()
            .all(|group| group.iter().any(|token| tokens.contains(token)))
    }

    pub(crate) fn has_unless_imported(&self) -> bool {
        self.unless_imported.is_some()
    }

    pub(crate) fn path_restricted(&self) -> bool {
        self.files.is_some() || self.ignores.is_some()
    }

    /// Whether the rule runs on the file at `path`, by its `files:` and `ignores:` globs. A glob
    /// matches the path as it was given, so it starts with `**/` to match at any depth.
    pub(crate) fn runs_on(&self, path: &Path) -> bool {
        !self.ignores.as_ref().is_some_and(|set| set.is_match(path))
            && self.files.as_ref().is_none_or(|set| set.is_match(path))
    }

    /// What the rule reports in the parsed file `root`: the shared scanner's matches that
    /// `metadata.holds`, `metadata.frame` and `metadata.frameScript` keep, or nothing when
    /// `metadata.unlessImported` silences the file. A rule without the Python checks reports
    /// every match.
    /// `disk` is where the file is, from which its imports are followed. Without it no import
    /// is read. A value proof starts from the pack's `library` as the file uses it.
    pub(crate) fn retain_matches<'r>(
        &self,
        root: &'r Root,
        matches: Vec<NodeMatch<'r, StrDoc<SupportLang>>>,
        disk: Option<&Path>,
        library: Library<'_, '_>,
        retain_ctx: &RetainContext<'_, 'r>,
    ) -> Vec<NodeMatch<'r, StrDoc<SupportLang>>> {
        if !self.python_checks {
            return matches;
        }
        let proven = |found: &NodeMatch<'r, StrDoc<SupportLang>>,
                      conditions: &[(String, Shape)]| {
            let context = found.ancestors().find(|node| {
                node.parent()
                    .is_some_and(|parent| matches!(&*parent.kind(), "block" | "module"))
            });
            context.is_none_or(|context| names::imports_match(found, &context))
                && conditions.iter().all(|(variable, shape)| {
                    (found.get_env().get_match(variable))
                        .is_none_or(|usage| names::holds(usage, shape, library))
                })
        };
        let frames_match = |found: &NodeMatch<'r, StrDoc<SupportLang>>,
                            roles: &[(String, frames::Role)]| {
            if roles.is_empty() {
                return true;
            }
            let frames = retain_ctx.frames.get_or_init(frames::Frames::new);
            roles.iter().all(|(variable, role)| {
                (found.get_env().get_match(variable)).is_none_or(|usage| frames.holds(usage, *role))
            })
        };
        let is_frame = |found: &NodeMatch<'r, StrDoc<SupportLang>>| {
            frames_match(found, &self.frames)
                && (self.unless_frames.is_empty() || !frames_match(found, &self.unless_frames))
        };
        let keys_unproven = |found: &NodeMatch<'r, StrDoc<SupportLang>>| {
            if !self.unless_keys_proven {
                return true;
            }
            let keys = retain_ctx
                .keys
                .get_or_init(crate::key_guarantees::KeyGuarantees::new);
            !keys.join_keys_proven(found.get_node())
        };
        let script = std::cell::OnceCell::new();
        let starts_script = |found: &NodeMatch<'r, StrDoc<SupportLang>>| {
            self.frame_script.is_none_or(|least| {
                let frames = retain_ctx.frames.get_or_init(frames::Frames::new);
                *script.get_or_init(|| frames.script_start(root, least)) == Some(found.node_id())
            })
        };
        let arrays_match = |found: &NodeMatch<'r, StrDoc<SupportLang>>,
                            reqs: &[(String, arrays::ArrayReq)]| {
            let array_facts = retain_ctx.arrays.get_or_init(|| arrays::Arrays::new(root));
            let env = found.get_env();
            reqs.iter().all(|(variable, req)| {
                env.get_match(variable)
                    .is_none_or(|usage| array_facts.holds(usage, req, env))
            })
        };
        let arrays_ok = |found: &NodeMatch<'r, StrDoc<SupportLang>>| {
            (self.arrays.is_empty() || arrays_match(found, &self.arrays))
                && (self.unless_arrays.is_empty() || !arrays_match(found, &self.unless_arrays))
        };
        let found: Vec<_> = matches
            .into_iter()
            .filter(|found| {
                proven(found, &self.holds)
                    && (self.unless_holds.is_empty() || !proven(found, &self.unless_holds))
                    && is_frame(found)
                    && arrays_ok(found)
                    && keys_unproven(found)
                    && starts_script(found)
            })
            .collect();
        let silenced = !found.is_empty()
            && (self.unless_imported.as_ref().zip(disk)).is_some_and(|(setting, disk)| {
                imports::any_loaded(disk, root, |module| {
                    module.root().find_all(setting).any(|setting| {
                        setting.ancestors().all(|parent| {
                            matches!(&*parent.kind(), "expression_statement" | "module")
                        })
                    })
                })
            });
        if silenced { Vec::new() } else { found }
    }
}

impl fmt::Debug for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rule")
            .field("id", &self.id)
            .field("fix", &self.fix)
            .field("since", &self.since)
            .field("until", &self.until)
            .finish_non_exhaustive()
    }
}
