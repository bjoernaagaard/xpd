//! Finds where the bundled rules match in a Python file, without compiling them for ast-grep.
//!
//! The compiled program of [`xpd_rules`] runs first. Only the documents that match somewhere then
//! become ast-grep rules, because their metadata checks, messages and fixes still read its tree.

use std::cell::RefCell;
use std::collections::HashSet;

use ast_grep_language::SupportLang;
use rayon::iter::{IntoParallelIterator, ParallelIterator};
use xpd_lint::{Linter, Scratch};
use xpd_python::{SynField, SynKind, SyntaxView};
use xpd_rule_ir::DocumentId;

use crate::pack;

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::default();
}

/// A place where a document matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Hit {
    document: DocumentId,
    pub(crate) start: u32,
    pub(crate) end: u32,
    pub(crate) kind: SynKind,
}

/// The matches of the documents of `linter` whose pack `runs`, by document and then in the order
/// of the file.
fn hits(linter: &Linter, view: &SyntaxView, src: &str, runs: impl FnMut(&str) -> bool) -> Vec<Hit> {
    let packs = linter.packs(runs);
    let (found, _) = SCRATCH.with_borrow_mut(|scratch| linter.scan(view, src, &packs, scratch));
    let hits = found.into_iter().map(|found| Hit {
        document: found.document,
        start: found.start,
        end: found.end,
        kind: found.kind,
    });
    let mut hits: Vec<Hit> = hits.collect();
    hits.sort_by_key(|hit| hit.document);
    hits
}

/// The matches of `document` among `hits`, which [`hits`] sorted.
pub(crate) fn hits_of(hits: &[Hit], document: DocumentId) -> &[Hit] {
    let start = hits.partition_point(|hit| hit.document < document);
    let len = hits[start..].partition_point(|hit| hit.document == document);
    &hits[start..start + len]
}

/// The top-level modules that a file imports.
fn imported_modules(view: &SyntaxView, src: &str) -> Vec<String> {
    let mut modules = Vec::new();
    let mut add = |name: &str| {
        let top = name.trim_start_matches('.').split('.').next();
        modules.extend(top.filter(|top| !top.is_empty()).map(str::to_owned));
    };
    for (index, node) in (0..).zip(view.nodes()) {
        match node.kind {
            SynKind::ImportStatement => {
                let names = view.children(index);
                for name in names.filter(|name| view.node(*name).field == SynField::Name) {
                    let target = match view.node(name).kind {
                        SynKind::AliasedImport => name + 1,
                        _ => name,
                    };
                    add(view.text(target, src));
                }
            }
            SynKind::ImportFromStatement => {
                let module = view
                    .children(index)
                    .find(|child| view.node(*child).field == SynField::ModuleName);
                if let Some(module) = module {
                    add(view.text(module, src));
                }
            }
            _ => {}
        }
    }
    modules
}

/// What the compiled rules found in one Python file.
#[derive(Debug)]
pub(crate) struct Detected {
    pub(crate) imported: Vec<String>,
    /// The matches of the bundled documents.
    pub(crate) bundled: Vec<Hit>,
}

impl Detected {
    /// Runs the bundled packs that apply to `src`, or only those of `selected`. `None` when the
    /// file is not Python or has a syntax error, because the tree of such a file is a guess that
    /// each parser makes in its own way. ast-grep then runs the rules.
    pub(crate) fn of(
        src: &str,
        language: SupportLang,
        selected: Option<&HashSet<&str>>,
    ) -> Option<Self> {
        if language != SupportLang::Python {
            return None;
        }
        let view = SyntaxView::parse(src);
        if view.error_count() > 0 {
            return None;
        }
        let imported = imported_modules(&view, src);
        let bundled = hits(xpd_rules::bundled_linter(), &view, src, |module| {
            pack::runs_compiled(module, src, &imported, selected)
        });
        Some(Self { imported, bundled })
    }
}

/// The matches in `view` of the documents of a project that belong to one of `modules`, or to no
/// pack.
pub(crate) fn local_hits(
    linter: &Linter,
    view: &SyntaxView,
    src: &str,
    modules: &[&str],
) -> Vec<Hit> {
    hits(linter, view, src, |module| {
        module.is_empty() || modules.contains(&module)
    })
}

/// The bundled documents that ast-grep has to know for a set of files.
#[derive(Debug, Clone, Default)]
pub(crate) struct Demand {
    /// The documents that match somewhere.
    documents: HashSet<DocumentId>,
    /// The words of the files that only ast-grep can scan. A document that none of them can match
    /// stays out.
    words: Option<HashSet<String>>,
}

impl Demand {
    /// What `src` needs, when `detected` is its [`Detected::of`].
    pub(crate) fn of(src: &str, language: SupportLang, detected: Option<&Detected>) -> Self {
        let mut demand = Self::default();
        if let Some(detected) = detected {
            let documents = detected.bundled.iter().map(|hit| hit.document);
            demand.documents = documents.collect();
        } else if language == SupportLang::Python {
            let mut words = HashSet::new();
            crate::scan::collect_ident_tokens(src, &mut words);
            demand.words = Some(words.into_iter().map(str::to_owned).collect());
        }
        demand
    }

    /// What all files need together.
    pub(crate) fn union(demands: impl IntoParallelIterator<Item = Self>) -> Self {
        demands
            .into_par_iter()
            .reduce(Self::default, |mut all, one| {
                all.extend(one);
                all
            })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.documents.is_empty() && self.words.is_none()
    }

    pub(crate) fn extend(&mut self, other: Self) {
        self.documents.extend(other.documents);
        if let Some(words) = other.words {
            self.words.get_or_insert_default().extend(words);
        }
    }

    /// Whether a run needs the document that compiled to `document` and matches only in a file
    /// with a word of each group in `tokens`. A document without a compiled form belongs to Rust
    /// code, which every run needs.
    pub(crate) fn needs(&self, document: Option<DocumentId>, tokens: &[&[&str]]) -> bool {
        document.is_none_or(|document| {
            self.documents.contains(&document)
                || self.words.as_ref().is_some_and(|words| {
                    let mut groups = tokens.iter();
                    groups.all(|group| group.iter().any(|token| words.contains(*token)))
                })
        })
    }

    /// Whether every bundled document that `other` needs is one that `self` needs too.
    pub(crate) fn covers(&self, other: &Self) -> bool {
        other.documents.is_subset(&self.documents)
            && (other.words.is_none() || pack::covers_words(self, other))
    }
}
