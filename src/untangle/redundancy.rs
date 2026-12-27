//! Redundant default-argument detector comparing call keywords against indexed library defaults.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use crate::index::{self, Library, Method};
use crate::repo_tree::gix_source::Listing;
use anyhow::Result;
use rayon::prelude::*;
use xpd_graph::{FindingKind as UntangleKind, FindingPlace, GraphFinding as Finding};
use xpd_python::SyntaxView;
use xpd_rules::workspace::default_args::{
    Callee, DefaultArgFacts, EXPLICIT_BY_RULE, Keyword, default_of, function_names, same_value,
};

const CLASSES_SHOWN: usize = 3;

/// The names of the functions in the Python files of the repository that `listing` surveys,
/// leaving out the files in `scanned`.
fn functions_outside(listing: &Listing, scanned: &HashSet<&Path>) -> HashSet<String> {
    let texts = listing.repo_texts(|path| {
        path.extension().is_some_and(|extension| extension == "py") && !scanned.contains(path)
    });
    texts
        .into_par_iter()
        .filter(|(_, text)| text.contains("def "))
        .flat_map_iter(|(_, text)| function_names(SyntaxView::parse(&text).root(&text)))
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
