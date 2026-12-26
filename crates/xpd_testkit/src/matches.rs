//! The match oracle: [`Linter`](xpd_lint::Linter) against ast-grep, for every bundled document.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ast_grep_config::{
    DeserializeEnv, GlobalRules, RuleConfig, SerializableGlobalRule, SerializableRuleConfig,
};
use ast_grep_core::matcher::MatcherExt;
use ast_grep_core::meta_var::MetaVariable;
use ast_grep_core::tree_sitter::{LanguageExt, StrDoc};
use ast_grep_core::{Matcher, NodeMatch};
use ast_grep_language::SupportLang;
use bit_set::BitSet;
use rayon::prelude::*;
use xpd_fix::edit::{range_of, text_of};
use xpd_lint::Scratch;
use xpd_python::SyntaxView;
use xpd_rules::bundled_linter;

use crate::corpus::repository;

/// The name under which ast-grep keeps the nodes that relational rules found. It is no
/// metavariable.
const LABEL: &str = "secondary";

/// A place where a document matches, with the text range of each metavariable. `$$$NAME` is a key
/// with its dollars, and has no range when it holds no node.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hit {
    pub document: String,
    pub start: usize,
    pub end: usize,
    pub captures: BTreeMap<String, Option<(usize, usize)>>,
    /// The bytes that the `fix` of the document replaces, and what it writes there.
    pub fix: Option<(usize, usize, String)>,
}

struct Document {
    pack_id: Option<usize>,
    name: String,
    config: RuleConfig<SupportLang>,
}

/// The bundled documents that match Python syntax, compiled by ast-grep.
pub struct Reference {
    documents: Vec<Document>,
    /// The positions of the documents that can match a kind of node, by the id of the kind.
    by_kind: Vec<Vec<usize>>,
}

fn yaml_files(folder: &Path) -> Vec<(String, String)> {
    let mut files: Vec<(String, String)> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "yml"))
        .map(|path| {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let yaml = fs::read_to_string(&path).expect("rule files are text");
            (stem.into_owned(), yaml)
        })
        .collect();
    files.sort();
    files
}

fn utilities(pack: &Path) -> GlobalRules {
    let utilities: Vec<SerializableGlobalRule<SupportLang>> = yaml_files(&pack.join("utils"))
        .iter()
        .map(|(_, yaml)| ast_grep_config::from_str(yaml).expect("bundled utilities parse"))
        .collect();
    DeserializeEnv::parse_global_utils(utilities).expect("bundled utilities compile")
}

impl Reference {
    /// Compiles every document in `rules`.
    pub fn load(rules: &Path) -> Self {
        let mut folders: Vec<(String, PathBuf)> = fs::read_dir(rules)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let folder = entry.path();
                folder
                    .is_dir()
                    .then(|| (entry.file_name().to_string_lossy().into_owned(), folder))
            })
            .collect();
        folders.sort();
        let program = bundled_linter().program();
        let documents: Vec<Document> = folders
            .into_par_iter()
            .flat_map(|(pack, folder)| {
                let pack_id = program
                    .packs
                    .iter()
                    .position(|name| name.as_str() == pack.as_str());
                let globals = utilities(&folder);
                let mut pack_documents = Vec::new();
                for (rule, yaml) in yaml_files(&folder) {
                    if rule == "pack" {
                        continue;
                    }
                    let configs =
                        ast_grep_config::from_multiple(&yaml).expect("bundled rules parse");
                    let configs: Vec<SerializableRuleConfig<SupportLang>> = configs;
                    for (position, config) in configs.into_iter().enumerate() {
                        let name = format!("{pack}/{rule}#{position}");
                        let config = RuleConfig::try_from(config, &globals)
                            .unwrap_or_else(|error| panic!("{name}: {error}"));
                        let metadata = serde_json::to_value(&config.metadata);
                        let metadata = metadata.expect("bundled metadata is plain data");
                        if metadata["rustAnalyzer"] != true {
                            pack_documents.push(Document {
                                pack_id,
                                name,
                                config,
                            });
                        }
                    }
                }
                pack_documents
            })
            .collect();
        let mut by_kind: Vec<Vec<usize>> = Vec::new();
        for (index, document) in documents.iter().enumerate() {
            let kinds = document.config.matcher.potential_kinds();
            for kind in &kinds.unwrap_or_else(|| panic!("{} names no kind", document.name)) {
                by_kind.resize(by_kind.len().max(kind + 1), Vec::new());
                by_kind[kind].push(index);
            }
        }
        Self { documents, by_kind }
    }

    pub fn len(&self) -> usize {
        self.documents.len()
    }

    pub fn is_empty(&self) -> bool {
        self.documents.is_empty()
    }

    /// The matches in `source`, sorted.
    pub fn hits(&self, source: &str) -> Vec<Hit> {
        self.hits_matching(source, |_| true)
    }

    /// The matches of `packs` in `source`, sorted.
    pub fn hits_for_packs(&self, source: &str, packs: &BitSet) -> Vec<Hit> {
        self.hits_matching(source, |document| {
            document.pack_id.is_some_and(|id| packs.contains(id))
        })
    }

    fn hits_matching(&self, source: &str, include: impl Fn(&Document) -> bool) -> Vec<Hit> {
        let document = SupportLang::Python.ast_grep(source);
        let mut hits = Vec::new();
        for node in document.root().dfs() {
            for index in self
                .by_kind
                .get(usize::from(node.kind_id()))
                .into_iter()
                .flatten()
            {
                let candidate = &self.documents[*index];
                if !include(candidate) {
                    continue;
                }
                if let Some(found) = candidate.config.matcher.match_node(node.clone()) {
                    hits.push(hit(&candidate.name, &candidate.config, &found));
                }
            }
        }
        hits.sort();
        hits
    }
}

fn hit(
    name: &str,
    config: &RuleConfig<SupportLang>,
    found: &NodeMatch<'_, StrDoc<SupportLang>>,
) -> Hit {
    let fix = config.fixer.first().map(|fixer| {
        let edit = found.make_edit(&config.matcher, fixer);
        let text = String::from_utf8(edit.inserted_text).expect("a fix writes text");
        (edit.position, edit.position + edit.deleted_length, text)
    });
    let env = found.get_env();
    let captures = env
        .get_matched_variables()
        .filter_map(|variable| match variable {
            MetaVariable::Capture(name, _) => {
                let range = env.get_match(&name)?.range();
                Some((name, Some((range.start, range.end))))
            }
            MetaVariable::MultiCapture(name) if name != LABEL => {
                let nodes = env.get_multiple_matches(&name);
                let range = nodes
                    .first()
                    .zip(nodes.last())
                    .map(|(first, last)| (first.range().start, last.range().end));
                Some((format!("$$${name}"), range))
            }
            _ => None,
        })
        .collect();
    Hit {
        document: name.to_owned(),
        start: found.range().start,
        end: found.range().end,
        captures,
        fix,
    }
}

/// The packs that xpd may run on `source`: those that run on every file, and those whose library
/// the file names.
pub fn gated_packs(source: &str) -> BitSet {
    static EVERY_FILE: OnceLock<Vec<String>> = OnceLock::new();
    let every_file = EVERY_FILE.get_or_init(|| {
        let folders = fs::read_dir(repository().join("rules"));
        let folders = folders.into_iter().flatten().flatten();
        folders
            .filter(|folder| {
                let manifest = fs::read_to_string(folder.path().join("pack.yml"));
                manifest.is_ok_and(|manifest| manifest.contains("everyFile: true"))
            })
            .map(|folder| folder.file_name().to_string_lossy().into_owned())
            .collect()
    });
    bundled_linter().packs(|pack| {
        source.contains(pack) || every_file.iter().any(|every_file| every_file == pack)
    })
}

/// The matches that the compiled engine finds in `source`, sorted.
pub fn compiled_hits(source: &str, scratch: &mut Scratch) -> Vec<Hit> {
    let packs = bundled_linter().packs(|_| true);
    compiled_hits_for_packs(source, &packs, scratch)
}

/// The matches of `packs` that the compiled engine finds in `source`, sorted.
pub fn compiled_hits_for_packs(source: &str, packs: &BitSet, scratch: &mut Scratch) -> Vec<Hit> {
    let linter = bundled_linter();
    let program = linter.program();
    let view = SyntaxView::parse(source);
    let (matches, _) = linter.scan(&view, source, packs, scratch);
    let mut session = linter.session(&view, source);
    let mut hits: Vec<Hit> = matches
        .iter()
        .map(|found| {
            let document = program.document(found.document);
            let captures = found.captures.iter().map(|captured| {
                let name = program.capture_name(captured.capture);
                let name = if captured.is_multiple() {
                    format!("$$${name}")
                } else {
                    name.to_owned()
                };
                let range = captured.range.clone();
                (
                    name,
                    range.map(|range| (range.start as usize, range.end as usize)),
                )
            });
            Hit {
                document: format!(
                    "{}/{}#{}",
                    program.pack_name(document),
                    document.rule,
                    document.position
                ),
                start: found.start as usize,
                end: found.end as usize,
                captures: captures.collect(),
                fix: session.fix(found).map(|edit| {
                    let range = range_of(&edit);
                    (range.start, range.end, text_of(&edit).to_owned())
                }),
            }
        })
        .collect();
    hits.sort();
    hits
}
