//! Redundant default-argument detector comparing call keywords against indexed library defaults.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use ast_grep_language::SupportLang;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::index::{self, Library, Method};
use crate::python_ast::{called_method_name, imports_of, root_name};
use crate::repo_tree::FindingPlace;
use crate::repo_tree::gix_source::Listing;
use crate::syntax::{Node, Root};

use super::{Finding, UntangleKind};

const CLASSES_SHOWN: usize = 3;

/// `(callee_leaf, keyword)` pairs where another xpd rule asks callers to spell the default out.
const EXPLICIT_BY_RULE: &[(&str, &str)] = &[
    ("KFold", "shuffle"),
    ("StratifiedKFold", "shuffle"),
    ("concat", "join"),
    ("contains", "regex"),
    ("cv", "shuffle"),
    ("first", "skipna"),
    ("groupby", "observed"),
    ("join", "how"),
    ("last", "skipna"),
    ("make_scorer", "greater_is_better"),
    ("merge", "how"),
    ("pivot_table", "aggfunc"),
    ("replace", "regex"),
    ("to_csv", "header"),
    ("to_csv", "index"),
];

/// Whether `(callee_leaf, kw_name)` is exempt from `untangle/default-argument`.
pub(crate) fn is_explicit_default_kwarg(callee_leaf: &str, kw_name: &str) -> bool {
    EXPLICIT_BY_RULE.contains(&(callee_leaf, kw_name))
}

/// What a call names as the thing it calls.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(super) enum Callee {
    /// A name of a library with its module, as `numpy.linspace`.
    Symbol(String),
    /// A method of a value whose class the file does not say, as `groupby`.
    Method(String),
}

/// A keyword argument with a literal value, which may repeat the default of the callee.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Keyword {
    pub(super) line: usize,
    pub(super) callee: Callee,
    pub(super) name: String,
    pub(super) value: String,
}

/// What one Python file gives the ledger.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(super) struct DefaultArgFacts {
    pub(super) keywords: Vec<Keyword>,
    /// The packages the file imports, by the first part of the module name.
    pub(super) packages: BTreeSet<String>,
    /// The names of the functions the file defines.
    pub(super) functions: Vec<String>,
    signatures: Vec<(String, Vec<String>)>,
    reexports: Vec<(String, String)>,
}

/// The text of `node` when it is a literal that a default could equal.
fn literal(node: &Node<'_>) -> Option<String> {
    let number = |node: &Node<'_>| matches!(node.kind().as_ref(), "integer" | "float");
    let plain = match node.kind().as_ref() {
        "integer" | "float" | "true" | "false" | "none" => true,
        "string" => crate::syntax::python_string_literal(node).is_some(),
        "unary_operator" => node.field("argument").is_some_and(|inner| number(&inner)),
        _ => false,
    };
    plain.then(|| node.text().into_owned())
}

/// What `call` calls, by the imports of the file. `None` for a call of the object itself.
fn callee(
    call: &Node<'_>,
    imports: &HashMap<String, String>,
    shadowed: &HashSet<String>,
) -> Option<Callee> {
    let function = call.field("function")?;
    let dotted = function.text();
    let plain = (dotted.split('.'))
        .all(|part| !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || c == '_'));
    let root = root_name(&function)?;
    if let (true, Some(module)) = (plain, imports.get(&root)) {
        if shadowed.contains(&root) {
            return crate::python_ast::resolved_call(call).map(Callee::Symbol);
        }
        let rest = dotted.strip_prefix(root.as_str()).unwrap_or("");
        return Some(Callee::Symbol(format!("{module}{rest}")));
    }
    let method = function.kind() == "attribute" && !matches!(root.as_str(), "self" | "cls");
    method
        .then(|| called_method_name(call).map(Callee::Method))
        .flatten()
}

/// The name and the default of a parameter as the source of a library writes it, as
/// `observed: bool = True`. `None` for a parameter with no default, or with one that a stub
/// file leaves out.
fn default_of(written: &str) -> Option<(&str, &str)> {
    let (parameter, default) = written.split_once('=')?;
    let name = parameter
        .split_once(':')
        .map_or(parameter, |(name, _)| name);
    let (name, default) = (name.trim(), default.trim());
    (!name.starts_with('*') && default != "...").then_some((name, default))
}

/// Whether the literal `passed` is the value `default`, whichever quotes a string has.
fn same_value(passed: &str, default: &str) -> bool {
    let unquoted = |text: &str| {
        let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        text.strip_prefix(quote)?
            .strip_suffix(quote)
            .map(str::to_owned)
    };
    match (unquoted(passed), unquoted(default)) {
        (Some(passed), Some(default)) => passed == default,
        (None, None) => passed == default,
        _ => false,
    }
}

/// The names of the functions in the Python files of the repository that `listing` surveys,
/// leaving out the files in `scanned`.
fn functions_outside(listing: &Listing, scanned: &HashSet<&Path>) -> HashSet<String> {
    let texts = listing.repo_texts(|path| {
        path.extension().is_some_and(|extension| extension == "py") && !scanned.contains(path)
    });
    texts
        .into_par_iter()
        .filter(|(_, text)| text.contains("def "))
        .flat_map_iter(|(_, text)| {
            let root = crate::syntax::parse_as(&text, SupportLang::Python);
            (root.root().dfs())
                .filter(|node| node.kind() == "function_definition")
                .filter_map(|node| node.field("name").map(|name| name.text().into_owned()))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The defaults of the library functions that the files call.
struct Defaults<'a> {
    library: Library,
    /// The parameters of each name that was looked up. `None` for a name the index lacks.
    symbols: HashMap<String, Option<Vec<String>>>,
    methods: HashMap<String, Vec<Method>>,
    /// The functions that the project defines, whose calls are not calls of a library.
    own: HashSet<String>,
    /// The repository whose other files `own` reads on the first call that a library default
    /// would match, so that the scanned paths do not change which names are the project's.
    /// `None` once read.
    unread: Option<(&'a Listing, HashSet<&'a Path>)>,
}

impl<'a> Defaults<'a> {
    fn from_facts(
        files: &[(&str, &'a Path, &DefaultArgFacts)],
        listing: &'a Listing,
    ) -> Result<Self> {
        let facts_list: Vec<&DefaultArgFacts> = files.iter().map(|(_, _, facts)| *facts).collect();
        let scanned = files.iter().map(|(_, absolute, _)| *absolute).collect();
        let packages: BTreeSet<String> = facts_list
            .iter()
            .flat_map(|facts| facts.packages.iter().cloned())
            .collect();
        let library = index::load_with_discovered(&[])?;
        let mut symbols = HashMap::new();
        for (name, parameters) in facts_list.iter().flat_map(|f| &f.signatures) {
            symbols
                .entry(name.clone())
                .and_modify(|p| *p = None)
                .or_insert_with(|| Some(parameters.clone()));
        }
        let edges = facts_list.iter().flat_map(|f| &f.reexports);
        for (target, alias) in crate::local_index::resolved_reexports(edges) {
            if let Some(params) = symbols.get(target).cloned() {
                symbols
                    .entry(alias.to_owned())
                    .and_modify(|p| *p = None)
                    .or_insert(params);
            }
        }
        Ok(Self {
            methods: index::methods(&library, &packages)?,
            library,
            symbols,
            own: facts_list
                .iter()
                .flat_map(|facts| facts.functions.iter().cloned())
                .collect(),
            unread: Some((listing, scanned)),
        })
    }

    /// Whether the project defines a function named `name`.
    fn defines(&mut self, name: &str) -> bool {
        if !self.own.contains(name)
            && let Some((listing, scanned)) = self.unread.take()
        {
            self.own.extend(functions_outside(listing, &scanned));
        }
        self.own.contains(name)
    }

    fn symbol(&mut self, name: &str) -> Result<Option<&[String]>> {
        if !self.symbols.contains_key(name) {
            let parameters = index::api(&self.library, name)?.map(|entry| entry.parameters_written);
            self.symbols.insert(name.to_owned(), parameters);
        }
        Ok(self.symbols[name].as_deref())
    }

    /// The evidence that `keyword` passes a default. `packages` holds the packages that its
    /// file imports. A method counts when every class of those packages that has a method of
    /// the name, with the parameter, gives it this default.
    fn passed(&mut self, keyword: &Keyword, packages: &BTreeSet<String>) -> Result<Option<String>> {
        let leaf = match &keyword.callee {
            Callee::Symbol(symbol) => symbol.rsplit('.').next().unwrap_or(symbol),
            Callee::Method(method) => method.as_str(),
        };
        if EXPLICIT_BY_RULE.contains(&(leaf, keyword.name.as_str())) {
            return Ok(None);
        }
        let is_default = |written: &String| {
            default_of(written).is_some_and(|(name, default)| {
                name == keyword.name && same_value(&keyword.value, default)
            })
        };
        let written = format!("`{}={}`", keyword.name, keyword.value);
        let method = match &keyword.callee {
            Callee::Symbol(symbol) => match self.symbol(symbol)? {
                Some(parameters) => {
                    let keywords = parameters.rsplit(|p| p == "/").next().unwrap_or_default();
                    return Ok((keywords.iter().any(is_default))
                        .then(|| format!("{written} passes the default of `{symbol}`.")));
                }
                None => symbol.rsplit('.').next().unwrap_or(symbol),
            },
            Callee::Method(method) => method,
        };
        if self.own.contains(method) {
            return Ok(None);
        }
        let has = |written: &String| {
            default_of(written).is_some_and(|(name, _)| name == keyword.name)
                || written.split([':', '=']).next().map(str::trim) == Some(keyword.name.as_str())
        };
        let classes: Vec<&Method> = (self.methods.get(method).into_iter().flatten())
            .filter(|(class, parameters)| {
                packages.contains(class.split('.').next().unwrap_or(class))
                    && parameters.iter().any(has)
            })
            .collect();
        let agree = !classes.is_empty()
            && (classes.iter()).all(|(_, parameters)| parameters.iter().any(is_default));
        if !agree {
            return Ok(None);
        }
        let mut names: Vec<String> = (classes.iter().take(CLASSES_SHOWN))
            .map(|(class, _)| class.clone())
            .collect();
        if classes.len() > CLASSES_SHOWN {
            names.push(format!("{} more", classes.len() - CLASSES_SHOWN));
        }
        Ok((!self.defines(method)).then(|| {
            format!(
                "{written} passes the default that `{method}` has in {}.",
                names.join(", ")
            )
        }))
    }
}

fn line(node: &Node<'_>) -> usize {
    node.start_pos().line() + 1
}

fn workspace_signatures(root: &Root, module: &str, facts: &mut DefaultArgFacts) {
    for def in root.root().named_children() {
        let function = match def.kind().as_ref() {
            "function_definition" => Some(def.clone()),
            "class_definition" => def.field("body").and_then(|body| {
                body.named_children().find(|item| {
                    item.kind() == "function_definition"
                        && item
                            .field("name")
                            .is_some_and(|name| name.text() == "__init__")
                })
            }),
            _ => continue,
        };
        let Some(name) = def.field("name") else {
            continue;
        };
        let parameters = function
            .into_iter()
            .flat_map(|f| crate::python_outline::function_parameters(root.source(), &f))
            .map(|p| p.written)
            .collect();
        facts
            .signatures
            .push((format!("{module}.{}", name.text()), parameters));
    }
}

pub(super) fn extract_default_arg_facts(
    root: &Root,
    module: Option<&str>,
    path: &std::path::Path,
) -> DefaultArgFacts {
    let mut facts = DefaultArgFacts::default();
    if let Some(module) = module {
        workspace_signatures(root, module, &mut facts);
        crate::local_index::collect_reexports(root, module, path, &mut facts.reexports);
    }
    let mut imports = HashMap::new();
    let mut shadowed = HashSet::new();
    for node in root.root().dfs() {
        match node.kind().as_ref() {
            "import_statement" | "import_from_statement" => {
                for (bound, module) in imports_of(&node) {
                    facts
                        .packages
                        .extend(module.split('.').next().map(str::to_owned));
                    if node.parent().is_none_or(|parent| parent.kind() != "module")
                        || imports.contains_key(&bound)
                    {
                        shadowed.insert(bound.clone());
                    }
                    imports.insert(bound, module);
                }
            }
            "identifier"
                if crate::names::is_parameter_name(&node)
                    || crate::names::is_bound(&node)
                        && crate::names::import_binding(&node).is_none() =>
            {
                shadowed.insert(node.text().into_owned());
            }
            "function_definition" => facts
                .functions
                .extend(node.field("name").map(|name| name.text().into_owned())),
            _ => {}
        }
    }
    for call in root.root().dfs().filter(|node| node.kind() == "call") {
        let Some(arguments) = call.field("arguments") else {
            continue;
        };
        let keywords: Vec<(usize, String, String)> = (arguments.children())
            .filter(|argument| argument.kind() == "keyword_argument")
            .filter_map(|argument| {
                let value = literal(&argument.field("value")?)?;
                Some((
                    line(&argument),
                    argument.field("name")?.text().into_owned(),
                    value,
                ))
            })
            .collect();
        if keywords.is_empty() {
            continue;
        }
        let Some(callee) = callee(&call, &imports, &shadowed) else {
            continue;
        };
        facts
            .keywords
            .extend(keywords.into_iter().map(|(kw_line, name, value)| Keyword {
                line: kw_line,
                callee: callee.clone(),
                name,
                value,
            }));
    }
    facts
}

/// The findings of `files`, each as its shown path, its path on disk and its facts. The names
/// of the functions in the other files of the repository that `listing` surveys count as the
/// project's.
pub(super) fn default_arguments_from_facts(
    files: &[(&str, &Path, &DefaultArgFacts)],
    listing: &Listing,
) -> Result<Vec<Finding>> {
    let mut findings = Vec::new();
    let mut defaults = None;
    for &(shown, _, facts) in files {
        for keyword in &facts.keywords {
            let defaults = match &mut defaults {
                Some(defaults) => defaults,
                None => defaults.insert(Defaults::from_facts(files, listing)?),
            };
            let Some(evidence) = defaults.passed(keyword, &facts.packages)? else {
                continue;
            };
            findings.push(Finding {
                kind: UntangleKind::DefaultArgument,
                places: vec![FindingPlace::line(shown, keyword.line)],
                evidence,
                symbol: Some(keyword.name.clone()),
            });
        }
    }
    Ok(findings)
}
