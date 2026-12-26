//! One lint rule: an ast-grep rule, plus the settings xpd reads from its `metadata`.

use std::cell::OnceCell;
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::ops::{Deref, Range};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use ast_grep_config::{RuleConfig, SerializableRule};
use ast_grep_core::NodeMatch;
use ast_grep_core::matcher::MatcherExt;
use ast_grep_core::meta_var::{MetaVarEnv, MetaVariable};
use ast_grep_core::tree_sitter::StrDoc;
use ast_grep_language::SupportLang;
use globset::{Glob, GlobBuilder, GlobSet, GlobSetBuilder};
use serde::Deserialize;
use xpd_facts::{ArrayReq, FactsHost, FileFacts, Role, Truth};
use xpd_rule_ir::DocumentId;

use crate::fix_safety::Applicability;
use crate::imports;
use crate::names::Shape;
use crate::rule_id::RuleId;
use crate::severity::Severity;
use crate::style::{Mark, Style};
use crate::syntax::{Node, Root};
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
    ($($(#[$attr:meta])* $field:ident: $ty:ty $(=> $pack_key:literal)? ; $hint:literal,)*) => {
        #[derive(Default, Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Metadata {
            $($(#[$attr])* $(#[serde(rename = $pack_key)])? $field: $ty,)*
        }

        const PACK_SETTINGS: &[&str] = &[$($($pack_key,)?) *];
        const METADATA_HINTS: &[&str] = &[$($hint,)*];
    };
}

metadata! {
    fix: Option<Applicability>; "fix: safe or unsafe",
    structural_fix: Option<crate::rewrite::StructuralFix> => "structuralFix"; "structuralFix: { ... }",
    rewrite: Option<crate::rewrite::algebra::RewriteSpec> => "rewrite"; "rewrite: { ... }",
    fix_plan: Option<crate::fix_spec::FixPlanSpec> => "fixPlan"; "fixPlan: { ... }",
    #[serde(default)]
    fix_imports: Vec<String> => "fixImports"; "fixImports: [\"...\"]",
    /// Several documents can report under the same name while keeping distinct IDs in ast-grep.
    public_id: Option<String>; "publicId: <name>",
    since: Option<Version> => "since"; "since: \"<version>\"",
    until: Option<Version> => "until"; "until: \"<version>\"",
    /// The captured variable must hold a value of the rule's shape.
    #[serde(default)]
    holds: BTreeMap<String, SerializableRule> => "holds"; "holds: { <VARIABLE>: <rule> }",
    /// Drops a match when the same proof as `holds` succeeds.
    #[serde(default)]
    unless_holds: BTreeMap<String, SerializableRule> => "unlessHolds"; "unlessHolds: { <VARIABLE>: <rule> }",
    /// Drops matches when an imported module contains the given shape.
    unless_imported: Option<SerializableRule> => "unlessImported"; "unlessImported: <rule>",
    style: Option<Mark>; "style: house",
    /// The captured variable must hold a pandas frame at the start of the statement.
    #[serde(default)]
    frame: BTreeMap<String, Role> => "frame"; "frame: { <VARIABLE>: any, parameter, frame, pandas, vector or owned }",
    /// Drops a match when every variable in `unlessFrame` satisfies its frame proof.
    #[serde(default)]
    unless_frame: BTreeMap<String, Role> => "unlessFrame"; "unlessFrame: { <VARIABLE>: <role> }",
    /// The captured variable must satisfy `NumPy` array facts proven from the file.
    #[serde(default)]
    array: BTreeMap<String, ArrayReq> => "array"; "array: { <VARIABLE>: { ... } }",
    /// Drops a match when every variable in `unlessArray` satisfies its static array proof.
    #[serde(default)]
    unless_array: BTreeMap<String, ArrayReq> => "unlessArray"; "unlessArray: { <VARIABLE>: { ... } }",
    /// Rule relies on IEEE-754 float reassociation or finiteness under `[tool.xpd] safe-numeric`.
    #[serde(default)]
    safe_numeric: bool => "safeNumeric"; "safeNumeric: true",
    /// The minimum number of top-level frame statements for the rule to match a script.
    frame_script: Option<usize> => "frameScript"; "frameScript: <count>",
    /// Drops a matched join call when both of its keys are proven unique.
    #[serde(default)]
    unless_keys_proven: bool => "unlessKeysProven"; "unlessKeysProven: true",
    /// Rule matching and diagnostic emission are owned by a Rust analyzer instead of ast-grep.
    #[serde(default)]
    rust_analyzer: bool => "rustAnalyzer"; "rustAnalyzer: true",
    /// Rule fix is executed by the workspace codemod driver (`xpd check --fix` / `--unsafe-fixes`).
    #[serde(default)]
    workspace_fix: bool => "workspaceFix"; "workspaceFix: true",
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
        serde_json::from_value(value).with_context(|| {
            let (last, rest) = METADATA_HINTS
                .split_last()
                .expect("metadata defines at least one field");
            format!("metadata may hold {} and {last}", rest.join(", "))
        })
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
    /// which the file's `xpd_facts` origins prove. A match that does not bind the variable is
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
    /// `xpd_facts` proves from the file.
    frames: Vec<(String, Role)>,
    /// Complement of `frames`, so a fallback rule stays silent when the safe variant matches.
    unless_frames: Vec<(String, Role)>,
    /// From `metadata.array`: each variable of the rule that must satisfy static `NumPy` array
    /// proofs from `xpd_facts`.
    arrays: Vec<(String, ArrayReq)>,
    /// Complement of `arrays`, so a fallback rule stays silent when the safe variant matches.
    unless_arrays: Vec<(String, ArrayReq)>,
    /// From `metadata.frameScript`: the fewest frame statements at the top of a module that
    /// make it a script, which `FileFacts::script_start` counts.
    frame_script: Option<usize>,
    /// From `metadata.unlessKeysProven`: the rule matches a join call, and a join whose two
    /// keys `xpd_facts` proves unique is left alone, because it cannot repeat a row.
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

/// The variables of a metadata map with their requirements. Each must be a variable of the rule.
fn defined_var_entries<T>(
    entries: BTreeMap<String, T>,
    config: &RuleConfig<SupportLang>,
    key: &str,
) -> Result<Vec<(String, T)>> {
    for variable in entries.keys() {
        ensure!(
            config.matcher.defined_vars().contains(variable.as_str()),
            "metadata.{key} names ${variable}, which the rule does not match"
        );
    }
    Ok(entries.into_iter().collect())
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
        "metadata.holds, unlessHolds, unlessImported, frame, unlessFrame, array, unlessArray, frameScript and unlessKeysProven read Python code, and the rule's language is {}",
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
        let frames = defined_var_entries(metadata.frame, &config, "frame")?;
        let unless_frames = defined_var_entries(metadata.unless_frame, &config, "unlessFrame")?;
        let arrays = defined_var_entries(metadata.array, &config, "array")?;
        let unless_arrays = defined_var_entries(metadata.unless_array, &config, "unlessArray")?;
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

    /// What the rule reports in the parsed file `root`: the shared scanner's matches that the
    /// metadata keeps, or nothing when `metadata.unlessImported` silences the file. A rule
    /// without the Python checks reports every match.
    /// `disk` is where the file is, from which its imports are followed. Without it no import
    /// is read. A value proof starts from the pack's `library` as the file uses it.
    pub(crate) fn retain_matches<'r>(
        &self,
        root: &'r Root,
        matches: Vec<NodeMatch<'r, StrDoc<SupportLang>>>,
        disk: Option<&Path>,
        library: Library<'_>,
        facts: &FactsOf<'_>,
    ) -> Vec<NodeMatch<'r, StrDoc<SupportLang>>> {
        if !self.python_checks {
            return matches;
        }
        let proof = Proof {
            root,
            library,
            facts,
        };
        let script = OnceCell::new();
        let starts_script = |found: &Match<'r>| {
            self.frame_script.is_none_or(|least| {
                *script.get_or_init(|| facts.script_start(least)) == Some(found.range())
            })
        };
        let found: Vec<_> = matches
            .into_iter()
            .filter(|found| {
                proof.imports_and_shapes_hold(found, &self.holds)
                    && (self.unless_holds.is_empty()
                        || !proof.imports_and_shapes_hold(found, &self.unless_holds))
                    && proof.frames(found, &self.frames)
                    && (self.unless_frames.is_empty() || !proof.frames(found, &self.unless_frames))
                    && proof.arrays(found, &self.arrays)
                    && (self.unless_arrays.is_empty() || !proof.arrays(found, &self.unless_arrays))
                    && !(self.unless_keys_proven && facts.join_keeps_rows(&found.range()))
                    && starts_script(found)
                    && !proof.is_foreign(found)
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

#[derive(Clone, Copy)]
pub(crate) struct Library<'p> {
    pub(crate) module: &'p str,
    /// The expression that stands for the library's module in this file. `None` in a file
    /// without the pack's `alsoOn` setting.
    pub(crate) stand_in: Option<&'p Shape>,
}

type Match<'r> = NodeMatch<'r, StrDoc<SupportLang>>;

pub(crate) struct FactsOf<'a> {
    host: &'a FactsHost,
    disk: Option<&'a Path>,
    text: &'a str,
    found: OnceCell<FileFacts>,
}

impl<'a> FactsOf<'a> {
    pub(crate) fn new(host: &'a FactsHost, disk: Option<&'a Path>, text: &'a str) -> Self {
        Self {
            host,
            disk,
            text,
            found: OnceCell::new(),
        }
    }

    pub(crate) fn cross_files(&self) -> bool {
        (self.found.get()).is_some_and(FileFacts::depends_on_other_files)
    }
}

impl Deref for FactsOf<'_> {
    type Target = FileFacts;

    fn deref(&self) -> &FileFacts {
        (self.found).get_or_init(|| self.host.file(self.disk, self.text))
    }
}

struct Proof<'p, 'r> {
    root: &'r Root,
    library: Library<'p>,
    facts: &'p FactsOf<'p>,
}

impl<'r> Proof<'_, 'r> {
    fn imports_and_shapes_hold(&self, found: &Match<'r>, conditions: &[(String, Shape)]) -> bool {
        let context = found.ancestors().find(|node| {
            (node.parent()).is_some_and(|parent| matches!(&*parent.kind(), "block" | "module"))
        });
        context.is_none_or(|context| self.imports_match(found, &context))
            && conditions.iter().all(|(variable, shape)| {
                (found.get_env().get_match(variable))
                    .is_none_or(|usage| self.holds(usage.clone(), shape))
            })
    }

    fn holds(&self, usage: Node<'r>, shape: &Shape) -> bool {
        let mut proven = false;
        let mut followed = HashSet::new();
        let mut open = vec![usage];
        while let Some(value) = open.pop() {
            if self.has_shape(&value, shape) {
                proven = true;
                continue;
            }
            if value.kind() != "identifier" {
                return false;
            }
            if !followed.insert(value.node_id()) {
                continue;
            }
            let Some(origins) = self.facts.origins(&value.range()) else {
                return false;
            };
            for origin in origins {
                let hinted = (origin.annotation)
                    .and_then(|hint| self.node_at(&hint))
                    .is_some_and(|hint| self.has_shape(&hint, shape));
                if hinted {
                    proven = true;
                    continue;
                }
                let Some(values) = origin.values else {
                    return false;
                };
                for value in values {
                    let Some(value) = self.node_at(&value) else {
                        return false;
                    };
                    open.push(value);
                }
            }
        }
        proven
    }

    fn has_shape(&self, value: &Node<'_>, shape: &Shape) -> bool {
        (shape.match_node(value.clone())).is_some_and(|found| {
            self.imports_match(&found, value)
                && ((self.library.stand_in).is_some_and(|stand_in| {
                    links(value).any(|link| stand_in.match_node(link).is_some())
                }) || (self.facts).starts_at_import(&value.range(), self.library.module))
        })
    }

    /// Whether the import aliases that the shape captured still name their modules in `context`.
    /// ast-grep compares repeated captures by their text, so a capture can be the import and not
    /// the use.
    fn imports_match(&self, found: &Match<'_>, context: &Node<'_>) -> bool {
        let env = found.get_env();
        env.get_matched_variables().all(|variable| {
            let MetaVariable::Capture(name, _) = variable else {
                return true;
            };
            let Some(alias) = env.get_match(&name) else {
                return true;
            };
            let is_alias = alias.parent().is_some_and(|import| {
                import.kind() == "aliased_import"
                    && (import.field("alias")).is_some_and(|own| own.node_id() == alias.node_id())
            });
            !is_alias || self.facts.alias_holds(&alias.range(), &context.range())
        })
    }

    fn frames(&self, found: &Match<'_>, roles: &[(String, Role)]) -> bool {
        roles.iter().all(|(variable, role)| {
            (found.get_env().get_match(variable))
                .is_none_or(|usage| self.facts.frame(&usage.range(), *role) == Truth::Yes)
        })
    }

    fn arrays(&self, found: &Match<'_>, required: &[(String, ArrayReq)]) -> bool {
        let env = found.get_env();
        required.iter().all(|(variable, required)| {
            env.get_match(variable).is_none_or(|usage| {
                let index = (required.guarded_index.as_ref())
                    .and_then(|index| resolve_index_spec(index, env));
                self.facts.array(&usage.range(), required, index)
            })
        })
    }

    /// Whether the match is about a value that is certainly none of the library. Around the call and
    /// in a capture, only an object of a project class counts: a rule can be about a list of arrays.
    fn is_foreign(&self, found: &Match<'_>) -> bool {
        xpd_facts::is_modelled(self.library.module)
            && (method_receiver(found)
                .is_some_and(|receiver| self.facts.is_foreign(&receiver.range()))
                || self
                    .outer_receiver((**found).clone())
                    .into_iter()
                    .chain(captured_receivers(found))
                    .any(|receiver| self.facts.is_project_object(&receiver.range())))
    }

    /// The object whose attribute the outermost call or indexer reads, also inside a call of a
    /// builtin such as `len`.
    fn outer_receiver<'t>(&self, node: Node<'t>) -> Option<Node<'t>> {
        let mut node = node;
        loop {
            node = match &*node.kind() {
                "assignment" | "augmented_assignment" => node.field("left")?,
                "expression_statement" | "parenthesized_expression" => {
                    node.named_children().next()?
                }
                "subscript" => return indexed(&node),
                "call" => {
                    if let Some(object) = method_receiver(&node) {
                        return Some(indexed(&object).unwrap_or(object));
                    }
                    (node.field("function"))
                        .filter(|function| self.facts.is_builtin(&function.range()))?;
                    node.field("arguments")?.named_children().next()?
                }
                _ => return None,
            };
        }
    }

    fn node_at(&self, range: &Range<usize>) -> Option<Node<'r>> {
        let mut node = self.root.root();
        loop {
            let inner = node.children().find(|child| {
                let own = child.range();
                own.start <= range.start && range.end <= own.end
            });
            node = inner?;
            if node.range() == *range {
                return Some(node);
            }
        }
    }
}

/// The captured values that the match reads an attribute of.
fn captured_receivers<'m, 't>(
    found: &'m Match<'t>,
) -> impl Iterator<Item = Node<'t>> + use<'m, 't> {
    let matched = found.range();
    let env = found.get_env();
    env.get_matched_variables().filter_map(move |variable| {
        let MetaVariable::Capture(name, _) = variable else {
            return None;
        };
        let object = env.get_match(&name)?.clone();
        let attribute = object.parent().filter(|own| own.kind() == "attribute")?;
        let own = attribute.range();
        let within = matched.start <= own.start && own.end <= matched.end;
        let is_object =
            (attribute.field("object")).is_some_and(|node| node.node_id() == object.node_id());
        (within && is_object).then_some(object)
    })
}

fn method_receiver<'t>(call: &Node<'t>) -> Option<Node<'t>> {
    let function = (call.kind() == "call").then(|| call.field("function"))??;
    (function.kind() == "attribute").then(|| function.field("object"))?
}

/// The object `x` of `x.loc[...]`, also below more subscripts.
fn indexed<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    let mut node = node.clone();
    while node.kind() == "subscript" {
        node = node.field("value")?;
    }
    let name = (node.kind() == "attribute").then(|| node.field("attribute"))??;
    xpd_models::sets::pandas::INDEXERS
        .contains(&&*name.text())
        .then(|| node.field("object"))?
}

fn links<'t>(value: &Node<'t>) -> impl Iterator<Item = Node<'t>> {
    std::iter::successors(Some(value.clone()), |link| match &*link.kind() {
        "call" => link.field("function"),
        "attribute" => link.field("object"),
        "type" => link.named_children().next(),
        _ => None,
    })
}

pub(crate) fn resolve_index_spec(
    spec: &str,
    env: &MetaVarEnv<'_, StrDoc<SupportLang>>,
) -> Option<i64> {
    if let Some(var) = spec.strip_prefix("-$") {
        let matched = env.get_match(var)?;
        let val = parse_int_literal(matched)?;
        return val.checked_neg();
    }
    if let Some(var) = spec.strip_prefix('$') {
        let matched = env.get_match(var)?;
        return parse_int_literal(matched);
    }
    spec.parse::<i64>().ok()
}

pub(crate) fn parse_int_literal(node: &Node<'_>) -> Option<i64> {
    match node.kind().as_ref() {
        "integer" => node.text().replace('_', "").parse::<i64>().ok(),
        "unary_operator" => {
            let op = node.field("operator")?;
            let arg = node.field("argument")?;
            let val = parse_int_literal(&arg)?;
            match op.text().as_ref() {
                "-" => val.checked_neg(),
                "+" => Some(val),
                _ => None,
            }
        }
        _ => None,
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

#[cfg(test)]
mod tests {
    use ast_grep_config::{GlobalRules, from_yaml_string};

    use super::*;

    #[test]
    fn metadata_error_lists_every_accepted_key() {
        let yaml = r#"
id: sample-rule
language: Python
severity: warning
message: sample
metadata:
  safeNumeric: "not-a-bool"
rule:
  pattern: foo()
"#;
        let globals = GlobalRules::default();
        let mut configs =
            from_yaml_string::<SupportLang>(yaml, &globals).expect("rule YAML should parse");
        let config = configs.pop().expect("one rule document");
        let err = Metadata::read(&config, Origin::LocalPack)
            .err()
            .expect("type error in metadata must fail");
        let message = err.to_string();
        for key in PACK_SETTINGS
            .iter()
            .copied()
            .chain(["fix", "publicId", "style"])
        {
            assert!(
                message.contains(key),
                "metadata error message omitted `{key}`: {message}"
            );
        }
    }
}
