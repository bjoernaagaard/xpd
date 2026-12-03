//! Look-alikes: functions, classes and modules that are no copy of one another and still do
//! much the same work. Two definitions are alike when most of their code is the same once the
//! names of variables and the values of literals are set aside, and more so when they also
//! share their parameters or the words of their names. A copy or a near copy has the same
//! structure, which `copy` and `near-copy` report. A look-alike may order its statements another
//! way, add a branch or leave one out.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::ledger::{FindingPlace, twins};
use crate::syntax::Node;

use super::zones::{Zone, classify_file_zone};
use super::{Finding, UntangleKind};

/// The fewest tokens of a function or class that can be a look-alike. A shorter one resembles
/// another by chance.
const TOKENS: usize = 40;
/// The fewest tokens of a function or class for commit-time `python/look-alike-definition`
/// reporting. Twice the advisory floor so merging two definitions into one parameterized
/// definition plus callers deletes code instead of adding wrapper overhead, while remaining
/// invariant to line wrapping by formatters.
const COMMIT_TOKENS: usize = 80;
/// The fewest tokens of a module that can be a look-alike.
const MODULE_TOKENS: usize = 200;
/// How many tokens in a row make one piece of code that two definitions can share.
const RUN: usize = 3;
/// The share of code, in percent, that makes two definitions alike on its own.
const ALIKE_PERCENT: usize = 80;
/// The share of code, in percent, that makes two definitions alike when their parameters or
/// the words of their names also agree.
const ALIKE_WITH_NAME_PERCENT: usize = 60;
/// The share of name words, in percent, that two names must have in common to agree.
const NAME_PERCENT: usize = 50;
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

/// What a definition is.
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

/// How strictly two definitions must match to be reported as look-alikes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MatchMode {
    /// Advisory `xpd untangle` report: uses both the plain and name/parameter similarity bars.
    Advisory,
    /// Commit-time `python/look-alike-definition` check: uses only `ALIKE_PERCENT`, skips
    /// same-named methods on different classes, and requires `COMMIT_TOKENS`.
    CommitTime,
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
    /// The same for two definitions with the same tokens.
    exact: u64,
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
            let fewest = match span.kind {
                DefinitionKind::Module => MODULE_TOKENS,
                DefinitionKind::Function | DefinitionKind::Class => TOKENS,
            };
            if end - first < fewest {
                return None;
            }
            let texts: Vec<&str> = leaves[first..end].iter().map(|leaf| leaf.text).collect();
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
                exact: hash_of(texts),
                runs: runs.into_iter().collect(),
            })
        })
        .collect()
}

/// The words of a name, in lower case: `load_priceData` gives `load`, `price` and `data`.
fn name_words(name: &str) -> BTreeSet<String> {
    let mut words = BTreeSet::new();
    let mut word = String::new();
    for letter in name.chars() {
        let starts_word = letter.is_uppercase() && word.chars().any(char::is_lowercase);
        if (!letter.is_alphanumeric() || starts_word) && !word.is_empty() {
            words.insert(std::mem::take(&mut word).to_lowercase());
        }
        if letter.is_alphanumeric() {
            word.push(letter);
        }
    }
    if !word.is_empty() {
        words.insert(word.to_lowercase());
    }
    words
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
    same_parameters: bool,
    /// The name words they have in common, when enough of them agree. Empty for equal names,
    /// which methods of one protocol share without doing the same work.
    words: Vec<String>,
}

/// Whether `a` and `b` are same-named methods on different classes implementing one interface.
fn same_named_methods_of_different_classes(a: &Definition, b: &Definition) -> bool {
    a.kind == DefinitionKind::Function
        && b.kind == DefinitionKind::Function
        && a.name == b.name
        && matches!(
            (a.enclosing_class, b.enclosing_class),
            (Some(class_a), Some(class_b)) if class_a != class_b
        )
}

fn likeness(
    a: &Definition,
    name_a: &str,
    b: &Definition,
    name_b: &str,
    mode: MatchMode,
) -> Option<Likeness> {
    if a.exact == b.exact {
        return None;
    }
    let shared = shared_count(&a.runs, &b.runs);
    let code = shared * 100 / (a.runs.len() + b.runs.len() - shared).max(1);
    let same_parameters = a.parameters.len() >= PARAMETERS && a.parameters == b.parameters;
    let (words_a, words_b) = (name_words(name_a), name_words(name_b));
    let common: Vec<String> = words_a.intersection(&words_b).cloned().collect();
    let all = words_a.union(&words_b).count().max(1);
    let words = if name_a != name_b && common.len() * 100 >= all * NAME_PERCENT {
        common
    } else {
        Vec::new()
    };
    let alike = match mode {
        MatchMode::Advisory => {
            code >= ALIKE_PERCENT
                || (code >= ALIKE_WITH_NAME_PERCENT && (same_parameters || !words.is_empty()))
        }
        MatchMode::CommitTime => code >= ALIKE_PERCENT,
    };
    alike.then_some(Likeness {
        code,
        same_parameters,
        words,
    })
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

    /// The pairs of definitions that are alike. A pair inside a pair of alike classes or
    /// modules is left out, so each look-alike is named once, at its full size.
    fn alike_pairs(&self) -> Vec<(At, At, Likeness)> {
        let compared: Vec<At> = (self.files.iter().enumerate())
            .filter(|(_, (file, _))| {
                let zone = classify_file_zone(Path::new(file));
                zone != Zone::Test && !zone.is_generated_or_vendor()
            })
            .flat_map(|(file, (_, definitions))| {
                (0..definitions.len()).map(move |index| (file, index))
            })
            .collect();
        self.alike_pairs_for(&compared, MatchMode::Advisory)
    }

    /// Computes look-alike pairs among `compared`, dropping pairs nested inside outer pairs.
    fn alike_pairs_for(&self, compared: &[At], mode: MatchMode) -> Vec<(At, At, Likeness)> {
        let mut alike: Vec<(At, At, Likeness)> = (candidate_pairs(self.files, compared)
            .into_iter())
        .filter(|&(first, other)| !self.contains(first, other) && !self.contains(other, first))
        .filter_map(|(first, other)| {
            let (a, b) = (self.definition(first), self.definition(other));
            if a.kind != b.kind {
                return None;
            }
            if mode == MatchMode::CommitTime && same_named_methods_of_different_classes(a, b) {
                return None;
            }
            let found = likeness(a, self.name_of(first), b, self.name_of(other), mode)?;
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

    /// The finding for the definitions `members`, of which `closest` are the most alike.
    fn finding(&self, members: &BTreeSet<At>, closest: &(At, At, Likeness)) -> Finding {
        let (first, other, found) = closest;
        let mut shares = vec![format!("{}% of their code", found.code)];
        if found.same_parameters {
            let parameters = self.definition(*first).parameters.join(", ");
            shares.push(format!("the parameters `{parameters}`"));
        }
        if !found.words.is_empty() {
            shares.push(format!("the name words `{}`", found.words.join("`, `")));
        }
        let mut names: Vec<String> = (members.iter().take(NAMES_SHOWN))
            .map(|&at| format!("`{}`", self.name_of(at)))
            .collect();
        if members.len() > NAMES_SHOWN {
            names.push(format!("{} more", members.len() - NAMES_SHOWN));
        }
        Finding {
            kind: UntangleKind::LookAlike,
            key: (members.iter())
                .map(|&at| format!("{}\t{}", self.files[at.0].0, self.name_of(at)))
                .collect::<Vec<_>>()
                .join("\n"),
            places: (members.iter())
                .map(|&at| FindingPlace::lines(self.files[at.0].0, self.definition(at).lines))
                .collect(),
            evidence: format!(
                "These {} {} do much the same work ({}). `{}` and `{}` share {}.",
                members.len(),
                self.definition(*first).kind.plural(),
                names.join(", "),
                self.name_of(*first),
                self.name_of(*other),
                shares.join(", ")
            ),
            weight: (members.iter()).map(|&at| self.definition(at).tokens).sum(),
        }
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

/// The look-alikes among the files people write. Tests repeat their setup on purpose, and
/// generated and vendored files are not refactored by hand.
pub(super) fn look_alike_findings(files: &[(&str, &[Definition])]) -> Vec<Finding> {
    let stems = (files.iter())
        .map(|(file, _)| {
            let stem = Path::new(file).file_stem();
            stem.map_or_else(String::new, |stem| stem.to_string_lossy().into_owned())
        })
        .collect();
    let surveyed = Files { files, stems };
    let alike = surveyed.alike_pairs();
    group_alike_pairs(&alike)
        .into_iter()
        .map(|(members, closest)| surveyed.finding(&members, closest))
        .collect()
}

/// Runs the look-alike detector on definitions within a single parsed file and maps each
/// look-alike group's earliest definition line (1-indexed) to its commit-time diagnostic message.
pub(crate) fn same_file_look_alike_messages(root: &Node<'_>) -> HashMap<usize, String> {
    let defs = definitions(root);
    let compared: Vec<At> = (0..defs.len())
        .filter(|&index| {
            defs[index].kind != DefinitionKind::Module && defs[index].tokens >= COMMIT_TOKENS
        })
        .map(|index| (0, index))
        .collect();
    if compared.len() < 2 {
        return HashMap::new();
    }
    let files = [("", defs.as_slice())];
    let surveyed = Files {
        files: &files,
        stems: vec![String::new()],
    };
    let alike = surveyed.alike_pairs_for(&compared, MatchMode::CommitTime);
    let mut messages = HashMap::new();
    for (members, closest) in group_alike_pairs(&alike) {
        let mut ordered: Vec<At> = members.iter().copied().collect();
        ordered.sort_by_key(|&at| surveyed.definition(at).lines);
        let Some(&first) = ordered.first() else {
            continue;
        };
        let kind = surveyed.definition(first).kind;
        let mut names: Vec<String> = ordered
            .iter()
            .take(NAMES_SHOWN)
            .map(|&at| format!("`{}`", surveyed.name_of(at)))
            .collect();
        if ordered.len() > NAMES_SHOWN {
            names.push(format!("{} more", ordered.len() - NAMES_SHOWN));
        }
        let message = format!(
            "These {} {} do much the same work ({}, {}% shared code). Merge them into one {} parameterized by what differs.",
            ordered.len(),
            kind.plural(),
            names.join(", "),
            closest.2.code,
            kind.singular(),
        );
        messages.insert(surveyed.definition(first).lines.0, message);
    }
    messages
}
