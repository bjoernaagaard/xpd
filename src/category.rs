//! Categories of public modules and the rules that guard their symbols.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::OnceLock;

use anyhow::{Result, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::pack_names::{RuleSymbol, TransformerMethods, is_module_name};

#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    JsonSchema,
    clap::ValueEnum,
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Category {
    Data,
    Numerics,
    Statistics,
    Features,
    Models,
    Evaluation,
    Optimization,
    Visualization,
    #[default]
    Workflow,
}

impl Category {
    pub(crate) fn with_transformer(
        self,
        transformer: TransformerMethods,
        explicit: Option<Self>,
    ) -> impl Iterator<Item = Self> {
        let evaluation_override = explicit == Some(Self::Evaluation);
        let has_feature_transform = transformer == TransformerMethods::Present
            && matches!(
                self,
                Self::Data | Self::Models | Self::Workflow | Self::Statistics | Self::Numerics
            );
        (!evaluation_override || self != Self::Features)
            .then_some(self)
            .into_iter()
            .chain((has_feature_transform && !evaluation_override).then_some(Self::Features))
            .chain(explicit)
    }
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Data => "data",
            Self::Numerics => "numerics",
            Self::Statistics => "statistics",
            Self::Features => "features",
            Self::Models => "models",
            Self::Evaluation => "evaluation",
            Self::Optimization => "optimization",
            Self::Visualization => "visualization",
            Self::Workflow => "workflow",
        })
    }
}

pub(crate) type Prefixes = BTreeMap<String, Category>;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Policy {
    pub(crate) default_category: Option<Category>,
    #[serde(default)]
    pub(crate) category_prefixes: Prefixes,
}

impl Policy {
    pub(crate) fn validate(&self, package: &str) -> Result<()> {
        for prefix in self.category_prefixes.keys() {
            ensure!(
                (prefix == package
                    || prefix
                        .strip_prefix(package)
                        .is_some_and(|s| s.starts_with('.')))
                    && prefix.split('.').all(is_module_name),
                "category prefix {prefix:?} must be a dotted module or symbol path under {package}"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "prefix")]
enum Source {
    Prefix(String),
    PackDefault,
    LegacyDefault,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Prefix(prefix) => write!(f, "prefix {prefix}"),
            Self::PackDefault => f.write_str("pack default"),
            Self::LegacyDefault => f.write_str("legacy default"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ModuleCategory {
    pub(crate) category: Category,
    source: Source,
}

impl Default for ModuleCategory {
    fn default() -> Self {
        Self {
            category: Category::Workflow,
            source: Source::LegacyDefault,
        }
    }
}

impl fmt::Display for ModuleCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.category, self.source)
    }
}

pub(crate) type Modules = BTreeMap<String, ModuleCategory>;

/// Optional schema-2 metadata for using a custom index outside its project.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct IndexCategories {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) default_category: Option<Category>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) module_categories: Modules,
}

#[derive(Debug)]
pub(crate) struct Categories {
    bundled: BTreeMap<String, Policy>,
    project: BTreeMap<String, Policy>,
}

impl Categories {
    pub(crate) fn from_policies(
        bundled: BTreeMap<String, Policy>,
        project: BTreeMap<String, Policy>,
    ) -> Self {
        Self { bundled, project }
    }

    pub(crate) fn default_for(&self, package: &str) -> Option<Category> {
        self.project
            .get(package)
            .and_then(|p| p.default_category)
            .or_else(|| self.bundled.get(package).and_then(|p| p.default_category))
    }

    pub(crate) fn has_policy(&self, package: &str) -> bool {
        self.bundled.contains_key(package)
            || self.project.get(package).is_some_and(|policy| {
                policy.default_category.is_some() || !policy.category_prefixes.is_empty()
            })
    }

    pub(crate) fn exact_category(&self, package: &str, path: &str) -> Option<Category> {
        let lookup = |policy: &Policy| policy.category_prefixes.get(path).copied();
        self.project
            .get(package)
            .and_then(lookup)
            .or_else(|| self.bundled.get(package).and_then(lookup))
    }

    pub(crate) fn module(&self, package: &str, module: &str) -> ModuleCategory {
        let mut candidate = module;
        loop {
            if let Some(category) = self.exact_category(package, candidate) {
                return ModuleCategory {
                    category,
                    source: Source::Prefix(candidate.to_owned()),
                };
            }
            let Some((parent, _)) = candidate.rsplit_once('.') else {
                break;
            };
            candidate = parent;
        }
        self.default_for(package)
            .map_or_else(ModuleCategory::default, |category| ModuleCategory {
                category,
                source: Source::PackDefault,
            })
    }

    /// The shipped graph stays available when an alternate index replaces symbols.
    pub(crate) fn bundled_rule(&self, package: &str, name: &str) -> BTreeSet<Category> {
        let modules = rule_modules();
        let mut categories = modules
            .binary_search_by_key(&name, |(id, _)| *id)
            .ok()
            .into_iter()
            .flat_map(|index| &modules[index].1)
            .flat_map(|(package, symbol, module, transformer)| {
                self.module(package, module)
                    .category
                    .with_transformer(*transformer, self.exact_category(package, symbol))
            })
            .collect::<BTreeSet<_>>();
        if categories.is_empty() {
            categories.insert(
                self.bundled
                    .get(package)
                    .and_then(|p| p.default_category)
                    .unwrap_or_default(),
            );
        }
        categories
    }
}

type RuleModulesEntry = (&'static str, Vec<RuleSymbol<'static>>);

static RULE_MODULES_BIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/rule_modules.bin"));

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("build writes u32 values"),
    )
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(
        bytes[offset..offset + 2]
            .try_into()
            .expect("build writes u16 values"),
    )
}

fn rule_modules() -> &'static [RuleModulesEntry] {
    static CACHE: OnceLock<Vec<RuleModulesEntry>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let string_count =
            usize::try_from(read_u32(RULE_MODULES_BIN, 0)).expect("string count fits usize");
        let data_start = 4 + (string_count + 1) * 4;
        let data_len = usize::try_from(read_u32(RULE_MODULES_BIN, 4 + string_count * 4))
            .expect("string data len fits usize");
        let str_at = |id: u32| -> &'static str {
            let idx = usize::try_from(id).expect("string id fits usize");
            let start = data_start
                + usize::try_from(read_u32(RULE_MODULES_BIN, 4 + idx * 4))
                    .expect("offset fits usize");
            let end = data_start
                + usize::try_from(read_u32(RULE_MODULES_BIN, 4 + (idx + 1) * 4))
                    .expect("offset fits usize");
            std::str::from_utf8(&RULE_MODULES_BIN[start..end]).expect("build writes UTF-8")
        };
        let mut cursor = data_start + data_len;
        let rule_count =
            usize::try_from(read_u32(RULE_MODULES_BIN, cursor)).expect("rule count fits usize");
        cursor += 4;
        let mut entries = Vec::with_capacity(rule_count);
        for _ in 0..rule_count {
            let id = str_at(read_u32(RULE_MODULES_BIN, cursor));
            cursor += 4;
            let sym_count = usize::from(read_u16(RULE_MODULES_BIN, cursor));
            cursor += 2;
            let mut syms = Vec::with_capacity(sym_count);
            for _ in 0..sym_count {
                let package = str_at(read_u32(RULE_MODULES_BIN, cursor));
                let symbol = str_at(read_u32(RULE_MODULES_BIN, cursor + 4));
                let module = str_at(read_u32(RULE_MODULES_BIN, cursor + 8));
                let transformer = if RULE_MODULES_BIN[cursor + 12] == 1 {
                    TransformerMethods::Present
                } else {
                    TransformerMethods::Absent
                };
                cursor += 13;
                syms.push((package, symbol, module, transformer));
            }
            entries.push((id, syms));
        }
        entries
    })
}

/// Only bundled rules have a shared symbol graph. Local rules and package checks use their owner.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) enum RuleCategory {
    Bundled,
    Default(Category),
}

impl RuleCategory {
    pub(crate) fn resolve(
        self,
        categories: &Categories,
        id: &crate::rule_id::RuleId,
    ) -> BTreeSet<Category> {
        match self {
            Self::Bundled => categories.bundled_rule(id.package(), &id.to_string()),
            Self::Default(category) => BTreeSet::from([category]),
        }
    }
}
