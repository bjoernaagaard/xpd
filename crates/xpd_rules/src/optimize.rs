//! The work that Python code does again or for nothing, read from the syntax of one file at a
//! time, including repeated calls, masks, loop-invariant work, and linear scans.

pub(crate) mod branches;
mod names;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;

use xpd_facts::calls::{CallEffect, CallEffects};
use xpd_models::sets::builtins::FRESH_ALLOCATORS;
use xpd_python::query::{called_method_name, code_children, imports_of, root_name};
use xpd_python::{PyNode, SynField, SynKind};

use branches::{
    GuardFact, arms, exclusive, guard_preds_contradict, guards_of, terminating_arm_ranges,
    unwrap_parens,
};
use names::{
    collect_aliases, collect_mutated_bindings, container_locals, expand_aliases, reads,
    result_mutated_in_loop, scope, targets, within, writes,
};

/// How many characters of code the evidence quotes.
const QUOTED_CHARS: usize = 60;

/// Calls that cost nothing worth saving, or that build a value each caller changes on its own.
const CHEAP: &[&str] = &[
    "abs",
    "bool",
    "callable",
    "cast",
    "decode",
    "dict",
    "encode",
    "endswith",
    "enumerate",
    "filter",
    "float",
    "format",
    "frozenset",
    "get",
    "getattr",
    "hasattr",
    "id",
    "int",
    "isinstance",
    "issubclass",
    "items",
    "keys",
    "len",
    "list",
    "lower",
    "lstrip",
    "map",
    "max",
    "min",
    "range",
    "repr",
    "reversed",
    "round",
    "rstrip",
    "set",
    "startswith",
    "str",
    "strip",
    "super",
    "tuple",
    "type",
    "upper",
    "values",
    "zip",
];

/// Single-pass iterators and generators whose results exhaust after one traversal.
const ITERATORS: &[&str] = &[
    "accumulate",
    "aiter",
    "batched",
    "chain",
    "combinations",
    "combinations_with_replacement",
    "compress",
    "cycle",
    "dropwhile",
    "filterfalse",
    "glob",
    "iglob",
    "islice",
    "iterdir",
    "iteritems",
    "iterrows",
    "itertuples",
    "pairwise",
    "permutations",
    "product",
    "rglob",
    "scandir",
    "starmap",
    "takewhile",
    "tee",
    "walk",
    "zip_longest",
];

/// Calls that return a boolean mask over an array or frame.
const MASK_CALLS: &[&str] = &[
    "between",
    "contains",
    "duplicated",
    "endswith",
    "fullmatch",
    "isfinite",
    "isin",
    "isinf",
    "isna",
    "isnan",
    "isnull",
    "match",
    "notna",
    "notnull",
    "startswith",
];

/// Fewest elements in a list literal inside a loop before membership testing is worth a set.
const LINEAR_LIST_LEN: usize = 4;

type Occurrence = (usize, Range<usize>);

type RepeatedGroup = (String, Vec<Occurrence>);

/// Work that one function does again or for nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub rule: &'static str,
    /// The lines of its places, the first of them first.
    pub lines: Vec<usize>,
    /// The byte ranges of the matched expressions in source order.
    pub spans: Vec<Range<usize>>,
    pub message: String,
}

impl Finding {
    fn at(rule: &'static str, node: PyNode<'_>, message: String) -> Self {
        Self {
            rule,
            lines: vec![node.line()],
            spans: vec![node.range()],
            message,
        }
    }
}

/// The code of `node` on one line, which is equal for equal code: only the space inside strings
/// is kept as it is written.
fn one_line(node: PyNode<'_>) -> String {
    let source = node.text();
    let start = node.range().start;
    let mut line = String::with_capacity(source.len());
    let mut done = 0;
    let push_code = |line: &mut String, code: &str| {
        for character in code.chars() {
            if !character.is_whitespace() {
                line.push(character);
            } else if !line.ends_with(' ') {
                line.push(' ');
            }
        }
    };
    for string in node.dfs().filter(|inner| inner.kind() == SynKind::String) {
        let range = string.range();
        let (from, to) = (range.start - start, range.end - start);
        if from < done {
            continue;
        }
        push_code(&mut line, &source[done..from]);
        line.push_str(&source[from..to]);
        done = to;
    }
    push_code(&mut line, &source[done..]);
    line
}

/// `text` on one line, cut to the length the evidence quotes.
fn quoted(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= QUOTED_CHARS {
        return text;
    }
    let cut: String = text.chars().take(QUOTED_CHARS).collect();
    format!("{cut}…")
}

/// `lines` as the evidence names them: `line 12`, `lines 12 and 15`, or `lines 12, 15 and 20`.
fn listed(lines: &[usize]) -> String {
    let distinct: BTreeSet<usize> = lines.iter().copied().collect();
    let text: Vec<String> = distinct.iter().map(usize::to_string).collect();
    match text.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("lines {} and {last}", rest.join(", ")),
        _ => format!("line {}", text.join("")),
    }
}

/// Whether `call` is worth computing once: it is no cheap built-in, it builds no object for its
/// caller, as a class does, and it is no single-pass iterator. What it does besides return its
/// value is for [`CallEffects::call`] to say.
fn pure(call: PyNode<'_>) -> bool {
    let Some(name) = called_method_name(call) else {
        return false;
    };
    !CHEAP.contains(&name)
        && !FRESH_ALLOCATORS.contains(&name)
        && !ITERATORS.contains(&name)
        && !name.starts_with("__")
        && !name.starts_with(char::is_uppercase)
        && call
            .parent()
            .is_none_or(|parent| parent.kind() != SynKind::Await)
        && !call
            .ancestors()
            .any(|above| above.kind() == SynKind::RaiseStatement)
}

/// Whether `node` is on the left side of an assignment, loop target or delete statement.
fn is_lhs(node: PyNode<'_>) -> bool {
    let mut child = node;
    for above in node.ancestors() {
        match above.kind() {
            SynKind::Assignment
            | SynKind::AugmentedAssignment
            | SynKind::ForStatement
            | SynKind::ForInClause => {
                if above
                    .field(SynField::Left)
                    .is_some_and(|left| left.range() == child.range())
                {
                    return true;
                }
                return false;
            }
            SynKind::DeleteStatement => return true,
            SynKind::PatternList
            | SynKind::TuplePattern
            | SynKind::ListPattern
            | SynKind::ParenthesizedExpression => {
                child = above;
            }
            _ => return false,
        }
    }
    false
}

/// Whether `node` builds a boolean mask over an array, series or frame.
fn is_mask_expr(node: PyNode<'_>) -> bool {
    match node.kind() {
        SynKind::ComparisonOperator | SynKind::BooleanOperator | SynKind::NotOperator => true,
        SynKind::BinaryOperator => node
            .field(SynField::Operator)
            .is_some_and(|op| matches!(op.text(), "&" | "|" | "^")),
        SynKind::UnaryOperator => node
            .field(SynField::Operator)
            .is_some_and(|op| op.text() == "~"),
        SynKind::ParenthesizedExpression => code_children(node)
            .next()
            .is_some_and(|inner| is_mask_expr(inner)),
        SynKind::Call => called_method_name(node).is_some_and(|name| MASK_CALLS.contains(&name)),
        _ => false,
    }
}

/// Whether `node` allocates a Python list value.
fn is_list_expr(node: PyNode<'_>) -> bool {
    match node.kind() {
        SynKind::List | SynKind::ListComprehension => true,
        SynKind::Call => {
            called_method_name(node).is_some_and(|name| matches!(name, "list" | "tolist"))
        }
        _ => false,
    }
}

/// Byte offset(s) where a write performed by `node` takes effect in evaluation order.
fn write_positions(node: PyNode<'_>) -> (usize, Option<usize>) {
    match node.kind() {
        SynKind::ForStatement => (
            node.field(SynField::Right)
                .map_or(node.range().start, |right| right.range().end),
            None,
        ),
        SynKind::ForInClause => (
            node.range().start,
            node.parent().map(|parent| parent.range().start),
        ),
        _ => (node.range().end, None),
    }
}

/// Maximum literal `.head(n)` / `.tail(n)` row count flagged by `materialized-for-one`.
pub const HEAD_TAIL_MAX: usize = 20;

/// Literal non-negative row count passed to `.head(...)` or `.tail(...)`, defaulting to 5 when
/// called with no arguments. Returns `None` for non-literal, negative, or unrecognized counts.
pub fn head_tail_count(args: PyNode<'_>) -> Option<usize> {
    let mut non_comment = code_children(args);
    let Some(arg) = non_comment.next() else {
        return Some(5);
    };
    if non_comment.next().is_some() {
        return None;
    }
    let value = if arg.kind() == SynKind::KeywordArgument {
        if arg.field(SynField::Name)?.text() != "n" {
            return None;
        }
        arg.field(SynField::Value)?
    } else {
        arg
    };
    let value = unwrap_parens(value);
    if value.kind() != SynKind::Integer {
        return None;
    }
    let cleaned: String = value.text().chars().filter(|c| *c != '_').collect();
    cleaned.parse::<usize>().ok()
}

/// One function, with the nodes of its own scope.
struct Function<'a, 't> {
    node: PyNode<'t>,
    name: &'t str,
    nodes: Vec<PyNode<'t>>,
    /// Each name the function changes, with the byte position where the change takes effect.
    writes: Vec<(&'t str, usize)>,
    /// Pairs of local names that may refer to the same object (`a = b`, `for a in (b, ...):`).
    aliases: Vec<(&'t str, &'t str)>,
    /// File-level bindings imported from `itertools`.
    itertools_names: &'a HashSet<&'t str>,
    /// What the calls of the file do besides return their value.
    effects: &'a CallEffects<'t>,
    /// Local names mutated in place by subscript, attribute, augmented assignment, or method call.
    mutated_bindings: HashSet<&'t str>,
    /// The calls worth computing once that have no known effect, in source order.
    calls: Vec<PyNode<'t>>,
    /// The lines of the calls that change state outside the program, such as a file write. A
    /// call that is not proven pure may read that state, so its result can differ across them.
    effectful_calls: Vec<PyNode<'t>>,
}

impl<'a, 't> Function<'a, 't> {
    fn new(
        node: PyNode<'t>,
        itertools_names: &'a HashSet<&'t str>,
        effects: &'a CallEffects<'t>,
    ) -> Option<Self> {
        let name = node
            .field(SynField::Name)
            .filter(|_| node.kind() == SynKind::FunctionDefinition)?
            .text();
        let body = node.field(SynField::Body)?;
        let mut nodes = Vec::new();
        scope(body, &mut nodes);
        let writes = (nodes.iter())
            .flat_map(|inner| {
                let mut names = writes(*inner);
                if inner.kind() == SynKind::Call {
                    names.extend(effects.mutated_arg_names(*inner));
                }
                let (first, second) = write_positions(*inner);
                names.into_iter().flat_map(move |name| {
                    std::iter::once((name, first)).chain(second.map(|pos| (name, pos)))
                })
            })
            .collect();
        let aliases = collect_aliases(&nodes);
        let mutated_bindings = collect_mutated_bindings(&nodes, effects);
        let mut function = Self {
            node,
            name,
            nodes,
            writes,
            aliases,
            itertools_names,
            effects,
            mutated_bindings,
            calls: Vec::new(),
            effectful_calls: Vec::new(),
        };
        let mut containers = container_locals(&function.nodes);
        if let Some(parameters) = function.node.field(SynField::Parameters) {
            for parameter in parameters
                .dfs()
                .filter(|inner| inner.kind() == SynKind::Identifier)
            {
                containers.remove(parameter.text());
            }
        }
        function.effectful_calls = (function.nodes.iter())
            .filter(|node| {
                node.kind() == SynKind::Call
                    && effects.call(**node) == CallEffect::Effectful
                    && !(effects.parts(**node) != CallEffect::Effectful
                        && node
                            .field(SynField::Function)
                            .filter(|function| function.kind() == SynKind::Attribute)
                            .and_then(|function| function.field(SynField::Object))
                            .is_some_and(|object| {
                                object.kind() == SynKind::Identifier
                                    && containers.contains(object.text())
                            }))
            })
            .copied()
            .collect();
        function.calls = (function.nodes.iter())
            .filter(|node| {
                node.kind() == SynKind::Call
                    && pure(**node)
                    && !function.uses_itertools(**node)
                    && !effects.returns_fresh(**node)
                    && effects.call(**node) != CallEffect::Effectful
            })
            .copied()
            .collect();
        Some(function)
    }

    fn uses_itertools(&self, call: PyNode<'t>) -> bool {
        let Some(function) = call.field(SynField::Function) else {
            return false;
        };
        match function.kind() {
            SynKind::Identifier => self.itertools_names.contains(function.text()),
            SynKind::Attribute => {
                root_name(function).is_some_and(|root| self.itertools_names.contains(&root))
            }
            _ => false,
        }
    }

    fn calls(&self) -> impl Iterator<Item = PyNode<'t>> {
        self.calls.iter().copied()
    }

    /// Whether two guard sets contradict on a variable that is not written between them.
    fn guards_contradict(
        &self,
        a: &[GuardFact<'t>],
        b: &[GuardFact<'t>],
        later_pos: usize,
    ) -> bool {
        for ga in a {
            for gb in b {
                if ga.var != gb.var || !guard_preds_contradict(&ga.pred, &gb.pred) {
                    continue;
                }
                let lo = ga.guard_pos.min(gb.guard_pos);
                let modified = self
                    .writes
                    .iter()
                    .any(|(name, at)| *name == ga.root && lo <= *at && *at <= later_pos);
                if !modified {
                    return true;
                }
            }
        }
        false
    }

    /// Whether a node of `kinds` around `node` in this function has one of the texts `found`.
    fn inside_any(&self, node: PyNode<'t>, kinds: &[SynKind], found: &HashSet<String>) -> bool {
        (node.ancestors())
            .take_while(|above| above.range() != self.node.range())
            .any(|above| kinds.contains(&above.kind()) && found.contains(&one_line(above)))
    }

    /// Lines and byte ranges of the first run of occurrences of one expression with nothing it
    /// reads written in between and not split across mutually exclusive branch arms.
    fn repeated_occurrences(&self, nodes: Vec<PyNode<'t>>) -> Option<Vec<(usize, Range<usize>)>> {
        if nodes.len() < 2 {
            return None;
        }
        let read = self.effects.reads(nodes[0]);
        let mut changed: Vec<usize> = (self.writes.iter())
            .filter(|(name, _)| read.contains(name))
            .map(|(_, pos)| *pos)
            .collect();
        if nodes[0].kind() == SynKind::Call && self.effects.call(nodes[0]) != CallEffect::Pure {
            changed.extend(self.effectful_calls.iter().map(|call| call.range().end));
        }
        let mut runs: Vec<Vec<PyNode<'t>>> = vec![Vec::new()];
        for node in nodes {
            let split = runs
                .last()
                .and_then(|run| run.last())
                .is_some_and(|before| {
                    (changed.iter())
                        .any(|at| before.range().end <= *at && *at <= node.range().start)
                });
            if split {
                runs.push(Vec::new());
            }
            runs.last_mut().expect("runs starts with one").push(node);
        }
        runs.into_iter().find_map(|run| {
            let paths: Vec<_> = run.iter().map(|node| arms(*node, self.node)).collect();
            let terms: Vec<_> = run
                .iter()
                .map(|node| terminating_arm_ranges(*node, self.node))
                .collect();
            let guards: Vec<_> = run.iter().map(|node| guards_of(*node, self.node)).collect();
            (0..run.len()).find_map(|first| {
                let items: Vec<(usize, Range<usize>)> = (first..run.len())
                    .filter(|other| {
                        *other == first
                            || (!exclusive(
                                &paths[first],
                                &terms[first],
                                &paths[*other],
                                run[*other].range(),
                            ) && !self.guards_contradict(
                                &guards[first],
                                &guards[*other],
                                run[*other].range().start,
                            ))
                    })
                    .map(|other| (run[other].line(), run[other].range()))
                    .collect();
                (items.len() > 1).then_some(items)
            })
        })
    }

    /// Whether the last value assigned to the local name `used` before it is read matches.
    fn last_value_matches(&self, used: PyNode<'t>, matches: impl Fn(PyNode<'t>) -> bool) -> bool {
        self.nodes
            .iter()
            .filter(|node| {
                node.kind() == SynKind::Assignment && node.range().end <= used.range().start
            })
            .filter(|node| {
                (node.field(SynField::Left))
                    .is_some_and(|l| l.kind() == SynKind::Identifier && l.text() == used.text())
            })
            .filter_map(|node| node.field(SynField::Right))
            .next_back()
            .is_some_and(matches)
    }

    /// Whether `node` is a name that a parameter declares as a plain number or string, or the
    /// length of something.
    fn is_scalar(&self, node: PyNode<'t>) -> bool {
        match node.kind() {
            SynKind::Call => called_method_name(node) == Some("len"),
            SynKind::Identifier => (self.node.field(SynField::Parameters).into_iter())
                .flat_map(code_children)
                .filter(|parameter| {
                    (parameter.field(SynField::Type)).is_some_and(|declared| {
                        matches!(declared.text(), "int" | "float" | "str" | "bool")
                    })
                })
                .any(|parameter| {
                    (parameter.field(SynField::Name))
                        .or_else(|| code_children(parameter).next())
                        .is_some_and(|name| name.text() == node.text())
                }),
            _ => false,
        }
    }

    /// Builds a repeated-call or repeated-mask finding for `text` across `occurrences`.
    fn repeated_finding(
        &self,
        rule: &'static str,
        action: &str,
        text: &str,
        occurrences: &[(usize, Range<usize>)],
    ) -> Finding {
        let lines: Vec<usize> = occurrences.iter().map(|(l, _)| *l).collect();
        let spans: Vec<Range<usize>> = occurrences.iter().map(|(_, r)| r.clone()).collect();
        Finding {
            rule,
            lines: lines.clone(),
            spans,
            message: format!(
                "{} {action} `{}` {} times, on {}, and changes nothing it reads in between.",
                self.name,
                quoted(text),
                lines.len(),
                listed(&lines)
            ),
        }
    }

    /// Whether `call` is directly bound to a local variable that is later mutated in place.
    fn assigned_to_mutated_binding(&self, call: PyNode<'t>) -> bool {
        let mut current = call;
        while let Some(parent) = current.parent() {
            if parent.kind() == SynKind::ParenthesizedExpression {
                current = parent;
                continue;
            }
            match parent.kind() {
                SynKind::Assignment => {
                    if parent
                        .field(SynField::Right)
                        .is_some_and(|right| right.range() == current.range())
                        && let Some(left) = parent.field(SynField::Left)
                    {
                        let mut bound = Vec::new();
                        targets(left, &mut bound);
                        return bound
                            .iter()
                            .any(|name| self.mutated_bindings.contains(name));
                    }
                }
                SynKind::NamedExpression => {
                    if parent
                        .field(SynField::Value)
                        .is_some_and(|value| value.range() == current.range())
                        && let Some(name) = parent.field(SynField::Name)
                    {
                        return root_name(name)
                            .is_some_and(|ident| self.mutated_bindings.contains(&ident));
                    }
                }
                _ => {}
            }
            break;
        }
        false
    }

    /// The calls that the function computes more than once with nothing changed in between.
    fn repeated(&self) -> (Vec<Finding>, HashSet<String>) {
        let mut by_text: std::collections::BTreeMap<String, Vec<PyNode<'t>>> =
            std::collections::BTreeMap::new();
        for call in self.calls() {
            by_text.entry(one_line(call)).or_default().push(call);
        }
        let mut found: Vec<RepeatedGroup> = Vec::new();
        for (text, calls) in by_text {
            if calls
                .iter()
                .any(|call| self.assigned_to_mutated_binding(*call))
            {
                continue;
            }
            if let Some(occurrences) = self.repeated_occurrences(calls) {
                found.push((text, occurrences));
            }
        }
        let texts: HashSet<String> = found.iter().map(|(text, _)| text.clone()).collect();
        let outermost = |text: &str| {
            (self.calls())
                .filter(|call| one_line(*call) == text)
                .any(|call| !self.inside_any(call, &[SynKind::Call], &texts))
        };
        let locals = (found.iter())
            .filter(|(text, _)| outermost(text))
            .map(|(text, occurrences)| {
                self.repeated_finding("repeated-call", "computes", text, occurrences)
            })
            .collect();
        (locals, texts)
    }

    /// Boolean masks and masked subscripts computed more than once with nothing written in
    /// between. Plain integer indexing such as `arr[i]` is left out.
    fn repeated_masks(&self, covered_calls: &HashSet<String>) -> Vec<Finding> {
        let mut candidates: Vec<PyNode<'t>> = Vec::new();
        for node in &self.nodes {
            match node.kind() {
                SynKind::Subscript if !is_lhs(*node) => {
                    let Some(idx) = node.field(SynField::Subscript) else {
                        continue;
                    };
                    let fancy = is_mask_expr(idx)
                        || (idx.kind() == SynKind::Identifier
                            && self.last_value_matches(idx, is_mask_expr))
                        || idx.kind() == SynKind::List;
                    if fancy {
                        candidates.push(*node);
                    }
                }
                SynKind::ComparisonOperator => {
                    let in_mask_use = node
                        .ancestors()
                        .find(|above| above.kind() != SynKind::ParenthesizedExpression)
                        .is_some_and(|parent| {
                            matches!(
                                parent.kind(),
                                SynKind::Subscript
                                    | SynKind::ArgumentList
                                    | SynKind::KeywordArgument
                            )
                        });
                    if in_mask_use && !code_children(*node).any(|part| self.is_scalar(part)) {
                        candidates.push(*node);
                    }
                }
                _ => {}
            }
        }
        let mut by_text: std::collections::BTreeMap<String, Vec<PyNode<'t>>> =
            std::collections::BTreeMap::new();
        for node in &candidates {
            by_text.entry(one_line(*node)).or_default().push(*node);
        }
        let mut found: Vec<RepeatedGroup> = Vec::new();
        for (text, nodes) in by_text {
            if let Some(occurrences) = self.repeated_occurrences(nodes) {
                found.push((text, occurrences));
            }
        }
        let mut covered: HashSet<String> = found.iter().map(|(text, _)| text.clone()).collect();
        covered.extend(covered_calls.iter().cloned());
        let kinds = [
            SynKind::Call,
            SynKind::Subscript,
            SynKind::ComparisonOperator,
        ];
        let outermost = |text: &str| {
            (candidates.iter())
                .filter(|node| one_line(**node) == text)
                .any(|node| !self.inside_any(*node, &kinds, &covered))
        };
        (found.iter())
            .filter(|(text, _)| outermost(text))
            .map(|(text, occurrences)| {
                self.repeated_finding(
                    "repeated-mask",
                    "evaluates mask or masked slice",
                    text,
                    occurrences,
                )
            })
            .collect()
    }

    /// The `for` loop or comprehension of this function that repeats `node`. A call in a `raise`
    /// or a `return` ends the loop, so it runs once. A `while` loop waits for something outside
    /// it to change, so a node in it is left out.
    fn loop_around(&self, node: PyNode<'t>) -> Option<PyNode<'t>> {
        let mut below = node;
        for above in node.ancestors() {
            if above.range() == self.node.range() {
                return None;
            }
            if matches!(
                above.kind(),
                SynKind::RaiseStatement | SynKind::ReturnStatement
            ) {
                return None;
            }
            match above.kind() {
                SynKind::ForStatement => {
                    let once = [SynField::Right, SynField::Alternative]
                        .into_iter()
                        .filter_map(|field| above.field(field))
                        .any(|part| part.range() == below.range());
                    if !once {
                        return Some(above);
                    }
                }
                SynKind::ListComprehension
                | SynKind::DictionaryComprehension
                | SynKind::SetComprehension
                | SynKind::GeneratorExpression => {
                    let first_iterable = (above.children())
                        .find(|child| child.kind() == SynKind::ForInClause)
                        .and_then(|clause| clause.field(SynField::Right));
                    let in_first_iterable = first_iterable.is_some_and(|iter| within(node, iter));
                    if !in_first_iterable {
                        return Some(above);
                    }
                }
                SynKind::WhileStatement => return None,
                _ => {}
            }
            below = above;
        }
        None
    }

    /// Returns the set of names written anywhere inside `repeating`, cached by its start byte,
    /// closed over callee-mutated arguments and local name aliases.
    fn loop_writes<'c>(
        &self,
        repeating: PyNode<'t>,
        cache: &'c mut HashMap<usize, HashSet<&'t str>>,
    ) -> &'c HashSet<&'t str> {
        cache.entry(repeating.range().start).or_insert_with(|| {
            let mut inside = vec![repeating];
            scope(repeating, &mut inside);
            let mut changed: HashSet<&'t str> = inside
                .iter()
                .flat_map(|node| {
                    let mut names = writes(*node);
                    if node.kind() == SynKind::Call {
                        names.extend(self.effects.mutated_arg_names(*node));
                    }
                    names
                })
                .collect();
            expand_aliases(&mut changed, &self.aliases);
            changed
        })
    }

    /// The calls that a loop or comprehension repeats though it changes nothing they read. A call
    /// with no argument counts only at the end of a chain of calls, as `.mean()` after a
    /// `groupby`, because such a call on a plain name often reads state that the loop changes.
    fn invariant(&self, loop_cache: &mut HashMap<usize, HashSet<&'t str>>) -> Vec<Finding> {
        let mut found: Vec<(PyNode<'t>, usize)> = Vec::new();
        for call in self.calls() {
            let used = call
                .parent()
                .is_none_or(|parent| parent.kind() != SynKind::ExpressionStatement);
            let chained = (call.field(SynField::Function))
                .filter(|function| function.kind() == SynKind::Attribute)
                .and_then(|function| function.field(SynField::Object))
                .is_some_and(|object| {
                    object
                        .dfs()
                        .any(|inner| matches!(inner.kind(), SynKind::Call | SynKind::Subscript))
                });
            let arguments = chained
                || (call.field(SynField::Arguments)).is_some_and(|arguments| {
                    arguments.children().any(xpd_python::PyNode::is_named)
                });
            if !used || !arguments {
                continue;
            }
            let Some(repeating) = self.loop_around(call) else {
                continue;
            };
            if result_mutated_in_loop(call, repeating)
                || (self.effects.call(call) != CallEffect::Pure
                    && self
                        .effectful_calls
                        .iter()
                        .any(|effect| within(*effect, repeating)))
            {
                continue;
            }
            let changed = self.loop_writes(repeating, loop_cache);
            if self.effects.reads(call).is_disjoint(changed) {
                found.push((call, repeating.line()));
            }
        }
        let texts: HashSet<String> = found.iter().map(|(call, _)| one_line(*call)).collect();
        let mut seen = HashSet::new();
        (found.iter())
            .filter(|(call, _)| !self.inside_any(*call, &[SynKind::Call], &texts))
            .filter(|(call, _)| seen.insert(one_line(*call)))
            .map(|(call, repeating)| {
                let text = one_line(*call);
                Finding {
                    rule: "loop-invariant-call",
                    lines: vec![call.line()],
                    spans: vec![call.range()],
                    message: format!(
                        "The loop on line {repeating} of {} computes `{}` on every pass, and changes nothing that the call reads.",
                        self.name,
                        quoted(&text)
                    ),
                }
            })
            .collect()
    }

    /// Full diffs, sorts, argsorts or cumulative sums built only to read one element or a small
    /// head/tail slice.
    fn materialized_for_one(&self) -> Vec<Finding> {
        let mut found = Vec::new();
        for node in &self.nodes {
            if node.kind() == SynKind::Subscript && !is_lhs(*node) {
                let Some(value) = node.field(SynField::Value) else {
                    continue;
                };
                let Some(idx) = node.field(SynField::Subscript) else {
                    continue;
                };
                let idx_text = one_line(idx);
                let reason = if value.kind() == SynKind::Call {
                    match (called_method_name(value), idx_text.as_str()) {
                        (Some("diff"), "0" | "-1") => Some(format!(
                            "builds the full diff array only to take element {idx_text}"
                        )),
                        (Some("sorted" | "sort"), "0" | "-1") => Some(format!(
                            "sorts the whole input only to take element {idx_text}, which min or max finds in one pass"
                        )),
                        (Some("argsort"), "0" | "-1") => Some(format!(
                            "computes a full argsort only to take element {idx_text}, which argmin or argmax finds in one pass"
                        )),
                        (Some("cumsum"), "-1") => Some(
                            "builds the full cumulative sum only to take its last element, which sum computes directly"
                                .to_owned(),
                        ),
                        _ => None,
                    }
                } else if value.kind() == SynKind::Attribute
                    && value
                        .field(SynField::Attribute)
                        .is_some_and(|attr| attr.text() == "iloc")
                    && value.field(SynField::Object).is_some_and(|obj| {
                        obj.kind() == SynKind::Call
                            && called_method_name(obj) == Some("sort_values")
                    })
                    && matches!(idx_text.as_str(), "0" | "-1")
                {
                    Some(format!(
                        "sorts the whole frame only to take row {idx_text}, which idxmin, idxmax, nsmallest or nlargest avoids"
                    ))
                } else {
                    None
                };
                if let Some(reason) = reason {
                    found.push(self.materialized_finding(*node, &reason));
                }
            } else if node.kind() == SynKind::Call
                && matches!(called_method_name(*node), Some("head" | "tail"))
                && let Some(function) = node.field(SynField::Function)
                && function.kind() == SynKind::Attribute
                && function.field(SynField::Object).is_some_and(|obj| {
                    obj.kind() == SynKind::Call && called_method_name(obj) == Some("sort_values")
                })
                && let Some(args) = node.field(SynField::Arguments)
            {
                if let Some(count) = head_tail_count(args)
                    && count <= HEAD_TAIL_MAX
                {
                    found.push(self.materialized_finding(
                        *node,
                        &format!(
                            "sorts the whole frame only to keep {count} rows, which nsmallest or nlargest avoids"
                        ),
                    ));
                }
            }
        }
        found
    }

    fn materialized_finding(&self, node: PyNode<'t>, reason: &str) -> Finding {
        let text = one_line(node);
        Finding {
            rule: "materialized-for-one",
            lines: vec![node.line()],
            spans: vec![node.range()],
            message: format!("`{}` in {} {reason}.", quoted(&text), self.name),
        }
    }

    /// O(n*m) scans inside loops: membership tests against a list, or filtering a whole frame on
    /// every iteration instead of grouping once.
    fn linear_scans(&self, loop_cache: &mut HashMap<usize, HashSet<&'t str>>) -> Vec<Finding> {
        let mut found = Vec::new();
        let mut seen = HashSet::new();
        for node in &self.nodes {
            let kind = node.kind();
            if kind != SynKind::ComparisonOperator && kind != SynKind::Subscript {
                continue;
            }
            if kind == SynKind::ComparisonOperator {
                let has_in = node
                    .children()
                    .any(|child| matches!(child.text(), "in" | "not in"));
                if !has_in {
                    continue;
                }
                let Some(rhs) = code_children(*node).last() else {
                    continue;
                };
                let linear_literal =
                    rhs.kind() == SynKind::List && code_children(rhs).count() >= LINEAR_LIST_LEN;
                let maybe_var =
                    rhs.kind() == SynKind::Identifier && self.last_value_matches(rhs, is_list_expr);
                if !linear_literal && !maybe_var {
                    continue;
                }
                let Some(repeating) = self.loop_around(*node) else {
                    continue;
                };
                let linear_var =
                    maybe_var && !self.loop_writes(repeating, loop_cache).contains(rhs.text());
                if linear_literal || linear_var {
                    let text = one_line(*node);
                    if seen.insert((node.line(), text.clone())) {
                        let evidence = format!(
                            "The loop on line {} of {} tests `{}` against a list on every pass; a set checks membership in constant time.",
                            repeating.line(),
                            self.name,
                            quoted(&text)
                        );
                        found.push(Finding::at("linear-scan-in-loop", *node, evidence));
                    }
                }
            } else if !is_lhs(*node)
                && let Some(value) = node.field(SynField::Value)
                && let Some(idx) = node.field(SynField::Subscript)
                && idx.kind() == SynKind::ComparisonOperator
            {
                let Some(repeating) = self.loop_around(*node) else {
                    continue;
                };
                let frame = if value.kind() == SynKind::Attribute
                    && value
                        .field(SynField::Attribute)
                        .is_some_and(|attr| attr.text() == "loc")
                {
                    value.field(SynField::Object).unwrap_or(value)
                } else {
                    value
                };
                let Some(frame_name) = root_name(frame) else {
                    continue;
                };
                let changed = self.loop_writes(repeating, loop_cache);
                if changed.contains(&frame_name) {
                    continue;
                }
                let filters_self = idx.dfs().any(|inner| {
                    inner.kind() == SynKind::Subscript
                        && inner
                            .field(SynField::Value)
                            .and_then(root_name)
                            .is_some_and(|name| name == frame_name)
                });
                let depends_on_loop = !reads(idx).is_disjoint(changed);
                if filters_self && depends_on_loop {
                    let text = one_line(*node);
                    if seen.insert((node.line(), text.clone())) {
                        let evidence = format!(
                            "The loop on line {} of {} filters `{frame_name}` with `{}` on every pass; grouping once avoids rescanning the frame.",
                            repeating.line(),
                            self.name,
                            quoted(&text)
                        );
                        found.push(Finding::at("linear-scan-in-loop", *node, evidence));
                    }
                }
            }
        }
        found
    }
}

/// What the functions of the file of `effects` do again or for nothing. A test repeats a call to say
/// what it checks, so do not ask about a test file.
pub fn findings(effects: &CallEffects<'_>) -> Vec<Finding> {
    let root = effects.root();
    let itertools_names = (root.dfs())
        .flat_map(imports_of)
        .filter(|(_, module)| module == "itertools" || module.starts_with("itertools."))
        .map(|(bound, _)| bound)
        .collect();
    let mut found = Vec::new();
    for node in root.dfs() {
        let Some(function) = Function::new(node, &itertools_names, effects) else {
            continue;
        };
        let mut loop_cache = HashMap::new();
        let (repeated, covered_calls) = function.repeated();
        found.extend(repeated);
        found.extend(function.repeated_masks(&covered_calls));
        found.extend(function.invariant(&mut loop_cache));
        found.extend(function.materialized_for_one());
        found.extend(function.linear_scans(&mut loop_cache));
    }
    found
}
