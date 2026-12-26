//! The settings of xpd for one project: the `[tool.xpd]` table of the closest `pyproject.toml`
//! that has one, and below that the user's own file, `$XDG_CONFIG_HOME/xpd/config.toml`.
//!
//! ```toml
//! # pyproject.toml
//! [tool.xpd]
//! style = "strict"
//! ```
//!
//! The user's file holds the same keys at its top, as in `style = "strict"`. A key that the
//! project file sets wins over the user's file. The project file also tolerates legacy
//! `[tool.xpd.doctor]` and `[tool.xpd.ratchet]` tables silently.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use ast_grep_language::SupportLang;
use toml_edit::TableLike;

use crate::codemod::files::is_valid_python_identifier;
use crate::reference_rules::ReferenceRules;
use crate::style::Style;
use crate::toml;

/// The file of a project that can hold xpd's settings.
const PROJECT_FILE: &str = "pyproject.toml";
/// The table of [`PROJECT_FILE`] that holds them.
const PROJECT_TABLE: [&str; 2] = ["tool", "xpd"];
/// The key of the house style.
const STYLE: &str = "style";
/// Legacy doctor table key, silently tolerated in existing `pyproject.toml` files.
const DOCTOR: &str = "doctor";
/// Legacy ratchet table key, silently tolerated in existing `pyproject.toml` files.
const RATCHET: &str = "ratchet";
/// The key of extra non-Python languages enabled for `xpd check`.
const LANGUAGES: &str = "languages";
/// The key toggling real-float reassociation-safe vectorization rules (default `true`).
const SAFE_NUMERIC: &str = "safe-numeric";
/// The key of `[tool.xpd.untangle]` project overrides.
const UNTANGLE: &str = "untangle";

/// One intentionally mirrored duplicate group exempted from `untangle/duplicate-definition`
/// unless its normalized similarity reaches 100% (exact clone).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct AllowedDuplicate {
    pub(crate) names: BTreeSet<String>,
    pub(crate) reason: String,
}

/// Project overrides under `[tool.xpd.untangle]`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct UntangleSettings {
    pub(crate) allowed_duplicates: Vec<AllowedDuplicate>,
    /// Dotted `module.function` validators that `untangle/inline-project-helper` matches by
    /// their raise guards (dynd/xpd#121).
    pub(crate) preferred_helpers: Vec<String>,
}

impl UntangleSettings {
    /// The names of each group in `allowed_duplicates`.
    pub(crate) fn duplicate_names(&self) -> Vec<&BTreeSet<String>> {
        (self.allowed_duplicates.iter())
            .map(|allowed| &allowed.names)
            .collect()
    }
}

/// What the settings files say for one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settings {
    pub(crate) style: Style,
    pub(crate) references: ReferenceRules,
    pub(crate) canonical_apis: BTreeMap<String, String>,
    pub(crate) untangle: UntangleSettings,
    pub(crate) languages: Vec<SupportLang>,
    pub(crate) safe_numeric: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            style: Style::default(),
            references: ReferenceRules::default(),
            canonical_apis: BTreeMap::new(),
            untangle: UntangleSettings::default(),
            languages: Vec::new(),
            safe_numeric: true,
        }
    }
}

impl Settings {
    /// The settings for the project in the folder `project`. A file that does not parse, a key
    /// that is no setting and a value that a setting does not take are errors that name the
    /// file.
    pub(crate) fn find(project: &Path) -> Result<Self> {
        Self::find_in(project, Path::new(""))
    }

    pub(crate) fn find_in(project: &Path, invocation_dir: &Path) -> Result<Self> {
        let (user_style, user_safe_numeric) = user_settings(invocation_dir)?;
        let mut settings = Self {
            style: user_style.unwrap_or_default(),
            safe_numeric: user_safe_numeric.unwrap_or(true),
            ..Self::default()
        };
        if let Some((file, doc)) = project_table(project)?
            && let Some(table) =
                toml::get(&doc, &PROJECT_TABLE).and_then(|item| item.as_table_like())
        {
            settings.style = style(
                table,
                &file,
                &[
                    STYLE,
                    "references",
                    "canonical-apis",
                    UNTANGLE,
                    LANGUAGES,
                    SAFE_NUMERIC,
                ],
                &[DOCTOR, RATCHET],
            )?
            .unwrap_or(settings.style);
            settings.safe_numeric =
                load_safe_numeric(table, &file)?.unwrap_or(settings.safe_numeric);
            settings.languages = load_languages(table, &file)?;
            settings.untangle = load_untangle(table, &file)?;
            settings.references = ReferenceRules::load(table, &file)?;
            settings.canonical_apis = canonical_apis(table, &file)?;
        }
        Ok(settings)
    }
}

fn canonical_apis(table: &dyn TableLike, file: &Path) -> Result<BTreeMap<String, String>> {
    let Some(item) = table.get("canonical-apis") else {
        return Ok(BTreeMap::new());
    };
    let Some(mapping) = item.as_table_like() else {
        bail!(
            "[tool.xpd.canonical-apis] in {} must be a table",
            file.display()
        );
    };
    let valid = |name: &str| name.contains('.') && name.split('.').all(is_valid_python_identifier);
    let mut apis = BTreeMap::new();
    for (external, value) in mapping.iter() {
        let internal = value.as_str().unwrap_or_default();
        if !valid(external) || !valid(internal) || external == internal {
            bail!(
                "invalid [tool.xpd.canonical-apis] entry {external} in {}: expected two distinct dotted Python names",
                file.display()
            );
        }
        apis.insert(external.to_owned(), internal.to_owned());
    }
    Ok(apis)
}

/// The closest `pyproject.toml` at or above `project` that has a `[tool.xpd]` table.
fn project_table(project: &Path) -> Result<Option<(PathBuf, toml::Toml)>> {
    let bound = crate::project::boundary();
    let project = std::fs::canonicalize(project).or_else(|_| std::path::absolute(project))?;
    for folder in project
        .ancestors()
        .take_while(|dir| bound.as_deref().is_none_or(|root| dir.starts_with(root)))
    {
        let file = folder.join(PROJECT_FILE);
        if let Some(doc) = toml::read(&file).map_err(|error| anyhow!(error))?
            && toml::get(&doc, &PROJECT_TABLE).is_some()
        {
            return Ok(Some((file, doc)));
        }
    }
    Ok(None)
}

/// The style and `safe-numeric` flag from the user's own file.
fn user_settings(invocation_dir: &Path) -> Result<(Option<Style>, Option<bool>)> {
    let Some(file) = user_file() else {
        return Ok((None, None));
    };
    match toml::read(&invocation_dir.join(&file)).map_err(|error| anyhow!(error))? {
        Some(doc) => {
            let table = doc.as_table();
            let s = style(table, &file, &[STYLE, SAFE_NUMERIC], &[])?;
            let sn = load_safe_numeric(table, &file)?;
            Ok((s, sn))
        }
        None => Ok((None, None)),
    }
}

/// Loads `[tool.xpd] safe-numeric = true|false` from `table` in `file`.
fn load_safe_numeric(table: &dyn TableLike, file: &Path) -> Result<Option<bool>> {
    let Some(item) = table.get(SAFE_NUMERIC) else {
        return Ok(None);
    };
    if let Some(flag) = item.as_bool() {
        return Ok(Some(flag));
    }
    let found = toml::Observed::of_item(item)
        .map_or_else(|| "an array of tables".to_owned(), |value| value.show());
    bail!(
        "invalid setting value in {}: {SAFE_NUMERIC} is {found}, and must be true or false",
        file.display()
    )
}

/// The user's settings file: `xpd/config.toml` in `$XDG_CONFIG_HOME`, or else in `.config` in
/// the home folder. On Windows the folder is `%APPDATA%`. `None` when the variables name no
/// folder.
fn user_file() -> Option<PathBuf> {
    let var = |name| env::var_os(name).filter(|value| !value.is_empty());
    let config = if let Some(config) = var("XDG_CONFIG_HOME") {
        PathBuf::from(config)
    } else if cfg!(windows) {
        PathBuf::from(var("APPDATA")?)
    } else {
        env::home_dir()?.join(".config")
    };
    Some(config.join("xpd").join("config.toml"))
}

/// The style that `table`, the settings table of `file`, sets. `None` when it sets none. A key
/// outside `keys` and `ignored` is an error.
fn style(
    table: &dyn TableLike,
    file: &Path,
    keys: &[&str],
    ignored: &[&str],
) -> Result<Option<Style>> {
    let file = file.display();
    if let Some((key, _)) = table
        .iter()
        .find(|(key, _)| !keys.contains(key) && !ignored.contains(key))
    {
        bail!(
            "unknown setting in {file}: xpd has no setting named {key}. It reads {}",
            join_list(keys)
        );
    }
    let Some(item) = table.get(STYLE) else {
        return Ok(None);
    };
    let named = item
        .as_str()
        .and_then(|name| Style::ALL.into_iter().find(|style| style.as_str() == name));
    if let Some(style) = named {
        return Ok(Some(style));
    }
    let found = toml::Observed::of_item(item)
        .map_or_else(|| "an array of tables".to_owned(), |value| value.show());
    let allowed: Vec<String> = (Style::ALL.iter())
        .map(|style| format!("{:?}", style.as_str()))
        .collect();
    bail!(
        "invalid setting value in {file}: {STYLE} is {found}, and the allowed values are {}",
        allowed.join(" and ")
    )
}

fn join_list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [only] => (*only).to_owned(),
        [first, second] => format!("{first} and {second}"),
        [head @ .., last] => format!("{} and {last}", head.join(", ")),
    }
}

/// Loads `[tool.xpd] languages = [...]` from `table` in `file`.
fn load_languages(table: &dyn TableLike, file: &Path) -> Result<Vec<SupportLang>> {
    let Some(item) = table.get(LANGUAGES) else {
        return Ok(Vec::new());
    };
    let display = file.display();
    let Some(array) = item.as_array() else {
        bail!("invalid setting value in {display}: {LANGUAGES} must be an array of language names");
    };
    let mut languages = Vec::new();
    for value in array {
        let Some(raw) = value.as_str() else {
            bail!("invalid setting value in {display}: each entry of {LANGUAGES} must be a string");
        };
        let mapped: &[SupportLang] = match raw.to_ascii_lowercase().as_str() {
            "python" | "py" => &[SupportLang::Python],
            "javascript" | "js" | "jsx" => &[SupportLang::JavaScript],
            "typescript" | "ts" => &[SupportLang::TypeScript, SupportLang::Tsx],
            "tsx" => &[SupportLang::Tsx],
            "go" => &[SupportLang::Go],
            "rust" | "rs" => &[SupportLang::Rust],
            _ => bail!(
                "invalid setting value in {display}: {LANGUAGES} does not support {raw:?}. Allowed values are python, javascript, typescript, tsx, go, and rust"
            ),
        };
        for &lang in mapped {
            if !languages.contains(&lang) {
                languages.push(lang);
            }
        }
    }
    Ok(languages)
}

/// Loads `[tool.xpd.untangle]` overrides from `table` in `file`.
fn load_untangle(table: &dyn TableLike, file: &Path) -> Result<UntangleSettings> {
    let Some(item) = table.get(UNTANGLE) else {
        return Ok(UntangleSettings::default());
    };
    let display = file.display();
    let Some(untangle_table) = item.as_table_like() else {
        bail!("[tool.xpd.untangle] in {display} must be a table");
    };
    for (key, _) in untangle_table.iter() {
        if !matches!(key, "allowed-duplicates" | "preferred-helpers") {
            bail!("unknown [tool.xpd.untangle] setting in {display}: {key}");
        }
    }
    let preferred_helpers = load_preferred_helpers(untangle_table, file)?;
    let Some(allowed_item) = untangle_table.get("allowed-duplicates") else {
        return Ok(UntangleSettings {
            allowed_duplicates: Vec::new(),
            preferred_helpers,
        });
    };
    let mut entries = Vec::new();
    if let Some(array) = allowed_item.as_array() {
        for value in array {
            let Some(inline) = value.as_inline_table() else {
                bail!(
                    "invalid [tool.xpd.untangle].allowed-duplicates entry in {display}: each item must be a table with `names` and `reason`"
                );
            };
            entries.push(parse_allowed_duplicate(inline, file)?);
        }
    } else if let Some(tables) = allowed_item.as_array_of_tables() {
        for entry in tables {
            entries.push(parse_allowed_duplicate(entry, file)?);
        }
    } else {
        bail!(
            "invalid [tool.xpd.untangle].allowed-duplicates in {display}: must be an array of tables"
        );
    }
    Ok(UntangleSettings {
        allowed_duplicates: entries,
        preferred_helpers,
    })
}

/// Loads `[tool.xpd.untangle].preferred-helpers`: dotted `module.function` names.
fn load_preferred_helpers(table: &dyn TableLike, file: &Path) -> Result<Vec<String>> {
    let Some(item) = table.get("preferred-helpers") else {
        return Ok(Vec::new());
    };
    let display = file.display();
    let Some(array) = item.as_array() else {
        bail!(
            "invalid [tool.xpd.untangle].preferred-helpers in {display}: must be an array of dotted `module.function` strings"
        );
    };
    let mut names = Vec::new();
    for value in array {
        let Some(name) = value
            .as_str()
            .filter(|s| s.split('.').count() >= 2 && s.split('.').all(is_valid_python_identifier))
        else {
            bail!(
                "invalid [tool.xpd.untangle].preferred-helpers entry in {display}: each item must be a dotted `module.function` name"
            );
        };
        if !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

fn parse_allowed_duplicate(entry: &dyn TableLike, file: &Path) -> Result<AllowedDuplicate> {
    let display = file.display();
    for (key, _) in entry.iter() {
        if !matches!(key, "names" | "reason") {
            bail!("unknown [tool.xpd.untangle].allowed-duplicates key in {display}: {key}");
        }
    }
    let Some(names_arr) = entry.get("names").and_then(|item| item.as_array()) else {
        bail!(
            "invalid [tool.xpd.untangle].allowed-duplicates entry in {display}: `names` must be an array of at least 2 strings"
        );
    };
    let mut names = BTreeSet::new();
    for value in names_arr {
        let Some(name) = value.as_str().filter(|s| !s.is_empty()) else {
            bail!(
                "invalid [tool.xpd.untangle].allowed-duplicates entry in {display}: `names` must contain nonempty strings"
            );
        };
        names.insert(name.to_owned());
    }
    if names.len() < 2 {
        bail!(
            "invalid [tool.xpd.untangle].allowed-duplicates entry in {display}: `names` must list at least 2 distinct definition names"
        );
    }
    let Some(reason) = entry
        .get("reason")
        .and_then(|item| item.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        bail!(
            "invalid [tool.xpd.untangle].allowed-duplicates entry in {display}: `reason` must be a nonempty string"
        );
    };
    Ok(AllowedDuplicate {
        names,
        reason: reason.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_doc(toml_src: &str) -> toml::Toml {
        toml_edit::Document::parse(toml_src.to_owned()).expect("valid test TOML")
    }

    #[test]
    fn unknown_project_setting_omits_ignored_legacy_keys() {
        let doc = parse_doc("[tool.xpd]\nunknown = true\n");
        let table = toml::get(&doc, &PROJECT_TABLE)
            .and_then(|item| item.as_table_like())
            .expect("xpd table");
        let err = style(
            table,
            Path::new("pyproject.toml"),
            &[
                STYLE,
                "references",
                "canonical-apis",
                UNTANGLE,
                LANGUAGES,
                SAFE_NUMERIC,
            ],
            &[DOCTOR, RATCHET],
        )
        .expect_err("unknown setting must fail");
        let message = err.to_string();
        assert!(message.contains("unknown"), "{message}");
        assert!(message.contains("style"), "{message}");
        assert!(message.contains("safe-numeric"), "{message}");
        assert!(!message.contains("doctor"), "{message}");
        assert!(!message.contains("ratchet"), "{message}");
    }

    #[test]
    fn legacy_doctor_and_ratchet_tables_remain_tolerated() {
        let doc = parse_doc(
            "[tool.xpd]\nstyle = \"strict\"\n[tool.xpd.doctor]\nfoo = 1\n[tool.xpd.ratchet]\nbar = 2\n",
        );
        let table = toml::get(&doc, &PROJECT_TABLE)
            .and_then(|item| item.as_table_like())
            .expect("xpd table");
        let loaded = style(
            table,
            Path::new("pyproject.toml"),
            &[
                STYLE,
                "references",
                "canonical-apis",
                UNTANGLE,
                LANGUAGES,
                SAFE_NUMERIC,
            ],
            &[DOCTOR, RATCHET],
        )
        .expect("legacy doctor and ratchet tables must remain accepted");
        assert_eq!(loaded, Some(Style::Strict));
    }

    #[test]
    fn preferred_helpers_rejects_python_keyword_segments() {
        let valid_doc = parse_doc(
            "[tool.xpd.untangle]\npreferred-helpers = [\"pkg.validators.check_nonempty\"]\n",
        );
        let valid_table = toml::get(&valid_doc, &PROJECT_TABLE)
            .and_then(|item| item.as_table_like())
            .expect("xpd table");
        let loaded = load_untangle(valid_table, Path::new("pyproject.toml"))
            .expect("valid dotted Python identifier should load");
        assert_eq!(
            loaded.preferred_helpers,
            vec!["pkg.validators.check_nonempty".to_owned()]
        );

        let invalid_doc =
            parse_doc("[tool.xpd.untangle]\npreferred-helpers = [\"pkg.async.check\"]\n");
        let invalid_table = toml::get(&invalid_doc, &PROJECT_TABLE)
            .and_then(|item| item.as_table_like())
            .expect("xpd table");
        assert!(
            load_untangle(invalid_table, Path::new("pyproject.toml")).is_err(),
            "Python keyword segment must be rejected"
        );
    }
}
