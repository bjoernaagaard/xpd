//! Look-alikes: functions, classes and modules that are no copy of one another and still do
//! much the same work. Two definitions are alike when most of their code is the same once the
//! names of variables and the values of literals are set aside, and more so when they also
//! share their parameters or the words of their names. A copy or a near copy has the same
//! structure, which `copy` and `near-copy` report. A look-alike may order its statements another
//! way, add a branch or leave one out.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};

use serde::{Deserialize, Serialize};

use crate::python_ast as twins;
use crate::syntax::Node;

/// The fewest tokens of a function or class for commit-time `python/look-alike-definition`
/// reporting. Twice the advisory floor so merging two definitions into one parameterized
/// definition plus callers deletes code instead of adding wrapper overhead, while remaining
/// invariant to line wrapping by formatters.
const COMMIT_TOKENS: usize = 80;
/// How many tokens in a row make one piece of code that two definitions can share.
const RUN: usize = 3;
/// The share of code, in percent, that makes two definitions alike on its own.
const ALIKE_PERCENT: usize = 80;
/// The fewest parameters that make equal parameter lists a sign of the same job.
const PARAMETERS: usize = 2;
/// How many sketch values describe the code of one definition.
const SKETCH: usize = 16;
/// How many sketch values two definitions must share in a row to be compared.
const BAND: usize = 2;
/// The most definitions in one group of candidates. A larger group is boilerplate.
const CROWD: usize = 48;
/// How many names the evidence of a finding lists.
const NAMES_SHOWN: usize = 4;

/// The syntax kinds of a function or method, in the languages ast-grep parses.
const FUNCTIONS: [&str; 6] = [
    "function_definition",
    "function_declaration",
    "function_item",
    "method_definition",
    "method_declaration",
    "method",
];
/// The syntax kinds of a class.
const CLASSES: [&str; 3] = ["class_definition", "class_declaration", "class"];
/// The parameter names that every method of a language carries.
const RECEIVERS: [&str; 3] = ["self", "cls", "this"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum DefinitionKind {
    Function,
    Class,
    Module,
}

impl DefinitionKind {
    fn singular(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Class => "class",
            Self::Module => "module",
        }
    }

    fn plural(self) -> &'static str {
        match self {
            Self::Function => "functions",
            Self::Class => "classes",
            Self::Module => "modules",
        }
    }
}

/// One function, class or module of a file, as far as look-alikes need it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Definition {
    kind: DefinitionKind,
    /// The name as the code writes it. Empty for a module, whose name is its file.
    name: String,
    /// Line span of the enclosing class when this definition is a direct method of a class.
    enclosing_class: Option<(usize, usize)>,
    /// The parameter names in order, without the receiver of a method.
    parameters: Vec<String>,
    /// The first and the last line, counted from 1.
    lines: (usize, usize),
    tokens: usize,
    /// Each run of tokens of the definition, once, with variable names and literal values
    /// set aside. Sorted.
    runs: Vec<u64>,
}

/// One token of a file, borrowing its slice from the module text.
struct Leaf<'a> {
    text: &'a str,
    kind: u16,
    /// Whether the token is a name, whose text may differ between look-alikes.
    is_name: bool,
    /// Whether the token is a literal value.
    is_literal: bool,
}

/// A definition before its tokens are known: what it is and where its tokens start and end.
struct Span {
    kind: DefinitionKind,
    name: String,
    enclosing_class: Option<(usize, usize)>,
    parameters: Vec<String>,
    lines: (usize, usize),
    leaves: (usize, usize),
}

fn hash_of(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// The first name below `node`, which for a parameter is the name of the parameter.
fn first_name(node: &Node<'_>) -> Option<String> {
    if node.children().len() == 0 {
        return node
            .kind()
            .contains("identifier")
            .then(|| node.text().into_owned());
    }
    node.children().find_map(|child| first_name(&child))
}

fn parameters_of(node: &Node<'_>) -> Vec<String> {
    let Some(list) = node.field("parameters") else {
        return Vec::new();
    };
    list.children()
        .filter(Node::is_named)
        .filter_map(|parameter| first_name(&parameter))
        .filter(|name| !RECEIVERS.contains(&name.as_str()))
        .collect()
}

/// Whether a leaf is formatting-only punctuation that a formatter may add or remove without
/// changing syntax meaning (a trailing comma or grouping parentheses around a tuple/expression).
fn is_formatting_punctuation(node: &Node<'_>) -> bool {
    let text = node.text();
    if text == "," {
        let mut next = node.next();
        while let Some(sibling) = next {
            if !sibling.kind().contains("comment") {
                return matches!(&*sibling.text(), ")" | "]" | "}");
            }
            next = sibling.next();
        }
        return false;
    }
    if matches!(&*text, "(" | ")") {
        return node
            .parent()
            .is_some_and(|parent| matches!(&*parent.kind(), "tuple" | "parenthesized_expression"));
    }
    false
}

fn collect_spans<'a>(
    node: &Node<'_>,
    source: &'a str,
    base: usize,
    leaves: &mut Vec<Leaf<'a>>,
    spans: &mut Vec<Span>,
    enclosing_class: Option<(usize, usize)>,
) {
    if twins::is_docstring(node) || node.kind() == "type" {
        return;
    }
    let children = node.children();
    if children.len() == 0 {
        let kind = node.kind();
        if !kind.contains("comment") && !is_formatting_punctuation(node) {
            let range = node.range();
            let text = source
                .get(range.start.saturating_sub(base)..range.end.saturating_sub(base))
                .unwrap_or("");
            leaves.push(Leaf {
                text,
                kind: node.kind_id(),
                is_name: kind.contains("identifier"),
                is_literal: ["string", "integer", "float", "number"]
                    .iter()
                    .any(|literal| kind.contains(literal)),
            });
        }
        return;
    }
    let kind = node.kind();
    let defined = if FUNCTIONS.contains(&kind.as_ref()) {
        Some(DefinitionKind::Function)
    } else if CLASSES.contains(&kind.as_ref()) {
        Some(DefinitionKind::Class)
    } else {
        None
    };
    let first = leaves.len();
    let span_lines = (node.start_pos().line() + 1, node.end_pos().line() + 1);
    let child_enclosing_class = match defined {
        Some(DefinitionKind::Class) => Some(span_lines),
        Some(DefinitionKind::Function) => None,
        _ => enclosing_class,
    };
    for child in children {
        collect_spans(&child, source, base, leaves, spans, child_enclosing_class);
    }
    let (Some(kind), Some(name)) = (defined, node.field("name")) else {
        return;
    };
    spans.push(Span {
        kind,
        name: name.text().into_owned(),
        enclosing_class: (kind == DefinitionKind::Function)
            .then_some(enclosing_class)
            .flatten(),
        parameters: parameters_of(node),
        lines: span_lines,
        leaves: (first, leaves.len()),
    });
}

/// What `leaves[at]` contributes to a run of a function. A called name, an attribute and a name
/// in a path such as `Self::Active` keep their text, because they say what the code does. Another name and a literal count by their
/// kind alone, so a renamed variable or another value leaves the run as it is.
fn function_token(leaves: &[Leaf<'_>], at: usize) -> u64 {
    let leaf = &leaves[at];
    let called = leaves.get(at + 1).is_some_and(|next| next.text == "(");
    let attribute = at > 0 && matches!(leaves[at - 1].text, "." | "::");
    if leaf.is_literal || (leaf.is_name && !called && !attribute) {
        hash_of(leaf.kind)
    } else {
        hash_of(leaf.text)
    }
}

/// What `leaf` contributes to a run of a class or a module. Every name keeps its text, because
/// two classes that declare other fields are other classes, however alike their layout is.
fn declaration_token(leaf: &Leaf<'_>) -> u64 {
    if leaf.is_literal {
        hash_of(leaf.kind)
    } else {
        hash_of(leaf.text)
    }
}

/// How many lines at the top of a file may say that a tool wrote it.
const HEADER_LINES: usize = 20;

/// Whether the top of `text` says that a tool wrote the file, which nobody refactors by hand.
fn is_marked_generated(text: &str) -> bool {
    (text.lines().take(HEADER_LINES))
        .any(|line| line.contains("DO NOT EDIT") || line.contains("@generated"))
}

/// The functions and classes of the tree below `root`, and the module as a whole. None for a
/// file that a tool wrote.
pub(crate) fn definitions(root: &Node<'_>) -> Vec<Definition> {
    let source = root.text();
    if is_marked_generated(&source) {
        return Vec::new();
    }
    let base = root.range().start;
    let mut leaves = Vec::new();
    let mut spans = Vec::new();
    collect_spans(root, &source, base, &mut leaves, &mut spans, None);
    spans.push(Span {
        kind: DefinitionKind::Module,
        name: String::new(),
        enclosing_class: None,
        parameters: Vec::new(),
        lines: (1, root.end_pos().line() + 1),
        leaves: (0, leaves.len()),
    });
    let in_functions: Vec<u64> = (0..leaves.len())
        .map(|at| function_token(&leaves, at))
        .collect();
    let in_declarations: Vec<u64> = leaves.iter().map(declaration_token).collect();
    spans
        .into_iter()
        .filter_map(|span| {
            let (first, end) = span.leaves;
            if span.kind == DefinitionKind::Module || end - first < COMMIT_TOKENS {
                return None;
            }
            let tokens = match span.kind {
                DefinitionKind::Function => &in_functions,
                DefinitionKind::Class | DefinitionKind::Module => &in_declarations,
            };
            let runs: BTreeSet<u64> = tokens[first..end].windows(RUN).map(hash_of).collect();
            Some(Definition {
                kind: span.kind,
                name: span.name,
                enclosing_class: span.enclosing_class,
                parameters: span.parameters,
                lines: span.lines,
                tokens: end - first,
                runs: runs.into_iter().collect(),
            })
        })
        .collect()
}

/// How many values the sorted lists `a` and `b` share.
fn shared_count(a: &[u64], b: &[u64]) -> usize {
    let (mut at_a, mut at_b, mut shared) = (0, 0, 0);
    while at_a < a.len() && at_b < b.len() {
        match a[at_a].cmp(&b[at_b]) {
            std::cmp::Ordering::Less => at_a += 1,
            std::cmp::Ordering::Greater => at_b += 1,
            std::cmp::Ordering::Equal => {
                shared += 1;
                at_a += 1;
                at_b += 1;
            }
        }
    }
    shared
}

/// The smallest values of the runs under `SKETCH` different orders. Two definitions that share
/// most of their runs share most of these values.
fn sketch(runs: &[u64]) -> [u64; SKETCH] {
    let mut smallest = [u64::MAX; SKETCH];
    for run in runs {
        for (order, least) in smallest.iter_mut().enumerate() {
            *least = (*least).min(hash_of((order, run)));
        }
    }
    smallest
}

/// A definition by the index of its file and its index among the definitions of that file.
type At = (usize, usize);

/// Why two definitions are alike.
struct Likeness {
    /// The share of code they have in common, in percent.
    code: usize,
}

/// Whether `a` and `b` are same-named methods on different classes implementing one interface.
fn same_named_methods_of_different_classes(
    first: At,
    a: &Definition,
    other: At,
    b: &Definition,
) -> bool {
    a.kind == DefinitionKind::Function
        && b.kind == DefinitionKind::Function
        && a.name == b.name
        && matches!(
            (a.enclosing_class, b.enclosing_class),
            (Some(class_a), Some(class_b)) if (first.0, class_a) != (other.0, class_b)
        )
}

fn likeness(a: &Definition, b: &Definition) -> Option<Likeness> {
    if a.runs.is_empty() || b.runs.is_empty() {
        return None;
    }
    let shared = shared_count(&a.runs, &b.runs);
    let code = shared * 100 / (a.runs.len() + b.runs.len() - shared).max(1);
    (code >= ALIKE_PERCENT).then_some(Likeness { code })
}

/// The pairs of definitions worth comparing: those that share a band of their sketches or a
/// list of parameters.
fn candidate_pairs(files: &[(&str, &[Definition])], compared: &[At]) -> BTreeSet<(At, At)> {
    let mut groups: HashMap<u64, Vec<At>> = HashMap::new();
    for &(file, index) in compared {
        let definition = &files[file].1[index];
        let values = sketch(&definition.runs);
        for (band, pair) in values.chunks(BAND).enumerate() {
            let key = hash_of((definition.kind, band, pair));
            groups.entry(key).or_default().push((file, index));
        }
        if definition.parameters.len() >= PARAMETERS {
            let key = hash_of((definition.kind, &definition.parameters));
            groups.entry(key).or_default().push((file, index));
        }
    }
    let mut pairs = BTreeSet::new();
    for group in groups.values().filter(|group| group.len() <= CROWD) {
        for (position, &first) in group.iter().enumerate() {
            for &other in &group[position + 1..] {
                pairs.insert((first.min(other), first.max(other)));
            }
        }
    }
    pairs
}

fn group_of(groups: &mut BTreeMap<At, At>, at: At) -> At {
    let parent = *groups.entry(at).or_insert(at);
    if parent == at {
        return at;
    }
    let root = group_of(groups, parent);
    groups.insert(at, root);
    root
}

/// The surveyed files, each with its path and its definitions.
struct Files<'f> {
    files: &'f [(&'f str, &'f [Definition])],
    /// The name of each file without its folder and ending, which names its module.
    stems: Vec<String>,
}

impl Files<'_> {
    fn definition(&self, (file, index): At) -> &Definition {
        &self.files[file].1[index]
    }

    fn name_of(&self, at: At) -> &str {
        let definition = self.definition(at);
        match definition.kind {
            DefinitionKind::Module => self.stems[at.0].as_str(),
            DefinitionKind::Function | DefinitionKind::Class => definition.name.as_str(),
        }
    }

    /// Whether `inner` lies inside `outer`, as a method lies inside its class.
    fn contains(&self, outer: At, inner: At) -> bool {
        let (a, b) = (self.definition(outer), self.definition(inner));
        outer.0 == inner.0 && outer != inner && a.lines.0 <= b.lines.0 && b.lines.1 <= a.lines.1
    }

    /// Computes look-alike pairs among `compared`, dropping pairs nested inside outer pairs.
    fn alike_pairs_for(&self, compared: &[At]) -> Vec<(At, At, Likeness)> {
        let mut alike: Vec<(At, At, Likeness)> = (candidate_pairs(self.files, compared)
            .into_iter())
        .filter(|&(first, other)| !self.contains(first, other) && !self.contains(other, first))
        .filter_map(|(first, other)| {
            let (a, b) = (self.definition(first), self.definition(other));
            if a.kind != b.kind {
                return None;
            }
            if same_named_methods_of_different_classes(first, a, other, b) {
                return None;
            }
            let found = likeness(a, b)?;
            Some((first, other, found))
        })
        .collect();
        let outer: Vec<(At, At)> = (alike.iter())
            .filter(|(first, _, _)| self.definition(*first).kind != DefinitionKind::Function)
            .map(|&(first, other, _)| (first, other))
            .collect();
        alike.retain(|&(first, other, _)| {
            !outer.iter().any(|&(a, b)| {
                (self.contains(a, first) && self.contains(b, other))
                    || (self.contains(a, other) && self.contains(b, first))
            })
        });
        alike
    }
}

/// One pair of look-alike definitions paired with their likeness score.
type AlikePair = (At, At, Likeness);

/// Groups look-alike pairs into connected components, paired with each component's closest pair.
fn group_alike_pairs(alike: &[AlikePair]) -> Vec<(BTreeSet<At>, &AlikePair)> {
    let mut groups = BTreeMap::new();
    for &(first, other, _) in alike {
        let (a, b) = (group_of(&mut groups, first), group_of(&mut groups, other));
        groups.insert(a.max(b), a.min(b));
    }
    let mut members: BTreeMap<At, BTreeSet<At>> = BTreeMap::new();
    let mut closest: BTreeMap<At, &AlikePair> = BTreeMap::new();
    for pair in alike {
        let root = group_of(&mut groups, pair.0);
        members.entry(root).or_default().extend([pair.0, pair.1]);
        let best = closest.entry(root).or_insert(pair);
        if pair.2.code > best.2.code {
            *best = pair;
        }
    }
    members
        .into_iter()
        .map(|(root, set)| (set, closest[&root]))
        .collect()
}

/// One group of duplicated or near-duplicate definitions across one or more workspace files.
#[derive(Debug, Clone)]
pub(crate) struct WorkspaceClone {
    pub(crate) places: Vec<(String, usize)>,
    pub(crate) symbol: String,
    pub(crate) message: String,
}

/// Runs the normalized AST clone detector across surveyed workspace files.
pub(crate) fn workspace_duplicate_findings(files: &[(&str, &[Definition])]) -> Vec<WorkspaceClone> {
    let mut compared = Vec::new();
    for (file_idx, (_, defs)) in files.iter().enumerate() {
        for (def_idx, def) in defs.iter().enumerate() {
            if def.kind != DefinitionKind::Module && def.tokens >= COMMIT_TOKENS {
                compared.push((file_idx, def_idx));
            }
        }
    }
    if compared.len() < 2 {
        return Vec::new();
    }
    let stems: Vec<String> = files
        .iter()
        .map(|(path, _)| {
            std::path::Path::new(path)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(path)
                .to_owned()
        })
        .collect();
    let surveyed = Files { files, stems };
    let alike = surveyed.alike_pairs_for(&compared);
    let mut findings = Vec::new();
    for (members, closest) in group_alike_pairs(&alike) {
        let mut ordered: Vec<At> = members.iter().copied().collect();
        ordered.sort_by(|&a, &b| {
            let def_a = surveyed.definition(a);
            let def_b = surveyed.definition(b);
            (files[a.0].0, def_a.lines.0, def_a.lines.1, &def_a.name).cmp(&(
                files[b.0].0,
                def_b.lines.0,
                def_b.lines.1,
                &def_b.name,
            ))
        });
        let Some(&first) = ordered.first() else {
            continue;
        };
        let kind = surveyed.definition(first).kind;
        let cross_file = ordered.iter().any(|&at| at.0 != first.0);
        let mut names: Vec<String> = ordered
            .iter()
            .take(NAMES_SHOWN)
            .map(|&at| {
                let name = surveyed.name_of(at);
                if cross_file {
                    format!("`{name}` (`{}`)", files[at.0].0)
                } else {
                    format!("`{name}`")
                }
            })
            .collect();
        if ordered.len() > NAMES_SHOWN {
            names.push(format!("{} more", ordered.len() - NAMES_SHOWN));
        }
        let places: Vec<(String, usize)> = ordered
            .iter()
            .map(|&at| (files[at.0].0.to_owned(), surveyed.definition(at).lines.0))
            .collect();
        let message = format!(
            "These {} {} share {}% normalized code ({}). Consolidate them into one canonical {} parameterized by what differs.",
            ordered.len(),
            kind.plural(),
            closest.2.code,
            names.join(", "),
            kind.singular(),
        );
        findings.push(WorkspaceClone {
            places,
            symbol: surveyed.name_of(first).to_owned(),
            message,
        });
    }
    findings.sort_by(|a, b| a.places.first().cmp(&b.places.first()));
    findings
}
