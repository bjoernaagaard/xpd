//! Which names of a Python file hold a frame whose key is proven unique, as far as the file
//! itself proves it.
//!
//! A join or a uniqueness check scans a key at run time. That scan repeats work when an
//! earlier operation already made the key unique. This module records, for a name at a
//! statement, the keys that are proven unique and the lines that prove them.
//!
//! An operation does one of three things to a guarantee.
//!
//! - It establishes one: `drop_duplicates(key)`, an aggregation of `groupby(key,
//!   as_index=False)`, Polars `group_by(key)` and `unique(subset=key)`, a join whose two sides
//!   are each validated or proven, and a check that stops the program on a duplicate, such as
//!   `assert df["k"].is_unique`.
//! - It preserves one: a row filter, a sort, a copy, a selection of columns that keeps the key.
//! - It invalidates every guarantee: anything else, such as `concat`, a conversion of the key,
//!   a write into the frame, `inplace=`, or passing a pandas frame to a call that may change it.
//!
//! A name that a loop, a branch or an import binds has no guarantee. A guarantee is never
//! guessed: an operation this module does not know proves nothing.
//!
//! pandas counts missing keys as equal to each other, in uniqueness and in joins. Polars
//! `validate=` ignores missing keys. So a guarantee carries a [`Strength`], and a Polars join
//! validation proves only [`Strength::AmongPresentKeys`].

use std::collections::BTreeSet;

use crate::names::{self, Binders, Binding};
use crate::syntax::{self, Node, Root};

/// How deep a value is followed through names and method chains before the proof gives up.
const PROOF_DEPTH: usize = 24;

/// Methods that reduce each group to one row, so that the group key is unique in the result.
const GROUP_AGGREGATORS: [&str; 20] = [
    "agg",
    "aggregate",
    "all",
    "any",
    "count",
    "first",
    "last",
    "len",
    "max",
    "mean",
    "median",
    "min",
    "n_unique",
    "nunique",
    "prod",
    "size",
    "std",
    "sum",
    "var",
    "sem",
];

/// Methods that keep each row at most once and change no value of a column.
const ROW_PRESERVERS: [&str; 12] = [
    "clone",
    "copy",
    "drop_nulls",
    "dropna",
    "head",
    "nlargest",
    "nsmallest",
    "query",
    "sort",
    "sort_values",
    "sort_index",
    "tail",
];

/// Methods and functions that read a frame passed to them and never change it.
const READ_ONLY_CALLEES: [&str; 16] = [
    "concat",
    "equals",
    "id",
    "isin",
    "isinstance",
    "join",
    "join_asof",
    "len",
    "merge",
    "merge_asof",
    "merge_ordered",
    "print",
    "repr",
    "str",
    "type",
    "vstack",
];

/// Methods that change the frame they are called on.
const RECEIVER_MUTATORS: [&str; 7] = [
    "append", "clear", "extend", "insert", "pop", "remove", "update",
];

/// Methods whose result is a boolean mask over rows, so that selecting by it filters rows.
const MASK_METHODS: [&str; 12] = [
    "between",
    "contains",
    "duplicated",
    "endswith",
    "is_in",
    "isin",
    "isna",
    "isnull",
    "notna",
    "notnull",
    "startswith",
    "is_not_null",
];

/// The library whose rules of equality a guarantee was proven under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Engine {
    Pandas,
    Polars,
}

/// How much a guarantee says about missing keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Strength {
    /// No two rows share a key that is present. Rows with a missing key may repeat.
    AmongPresentKeys,
    /// No two rows share a key, with missing keys counted as equal to each other.
    AllKeys,
}

/// One line that a proof rests on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProofStep {
    pub(crate) line: usize,
    pub(crate) operation: &'static str,
}

/// A key that is proven unique in the frame a name holds.
#[derive(Debug, Clone)]
pub(crate) struct KeyGuarantee {
    pub(crate) key: BTreeSet<String>,
    pub(crate) engine: Engine,
    pub(crate) strength: Strength,
    /// The lines the proof rests on, the establishing one first.
    pub(crate) steps: Vec<ProofStep>,
}

impl KeyGuarantee {
    fn established(
        key: BTreeSet<String>,
        engine: Engine,
        at: &Node<'_>,
        operation: &'static str,
    ) -> Self {
        Self {
            key,
            engine,
            strength: Strength::AllKeys,
            steps: vec![ProofStep {
                line: line_of(at),
                operation,
            }],
        }
    }

    /// Whether this guarantee makes `key` unique at `strength` or better. A key that is unique
    /// stays unique when more columns join it.
    fn covers(&self, key: &BTreeSet<String>, strength: Strength) -> bool {
        self.key.is_subset(key) && self.strength >= strength
    }

    /// The proof as text, such as `line 8 (groupby)`.
    pub(crate) fn proof(&self) -> String {
        self.steps
            .iter()
            .map(|step| format!("line {} ({})", step.line, step.operation))
            .collect::<Vec<_>>()
            .join(", then ")
    }
}

/// Reads the column names that an argument spells out or that a name it passes holds.
type Resolver<'r, 't> = &'r dyn Fn(&Node<'t>) -> Option<BTreeSet<String>>;

/// The cardinality that `validate=` asks a join to check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Validation {
    OneToOne,
    OneToMany,
    ManyToOne,
    ManyToMany,
}

impl Validation {
    fn of(text: &str) -> Option<Self> {
        match text {
            "1:1" | "one_to_one" => Some(Self::OneToOne),
            "1:m" | "one_to_many" => Some(Self::OneToMany),
            "m:1" | "many_to_one" => Some(Self::ManyToOne),
            "m:m" | "many_to_many" => Some(Self::ManyToMany),
            _ => None,
        }
    }

    fn checks_left(self) -> bool {
        matches!(self, Self::OneToOne | Self::OneToMany)
    }

    fn checks_right(self) -> bool {
        matches!(self, Self::OneToOne | Self::ManyToOne)
    }
}

/// A join call with what its arguments say.
struct JoinSite<'t> {
    left: Node<'t>,
    right: Node<'t>,
    key: BTreeSet<String>,
    validation: Option<Validation>,
    /// Whether the call has a `validate=` this module cannot read, such as a variable.
    unread_validation: bool,
    how: String,
    /// Whether the method is `merge`, which only pandas has.
    is_merge: bool,
}

/// A uniqueness test of one key of one name, such as `df["k"].is_unique`.
struct KeyTest {
    name: String,
    key: BTreeSet<String>,
    /// Whether the expression is true when the key is unique.
    true_when_unique: bool,
    engine: Engine,
}

/// A runtime check that repeats a guarantee, for the optimize ledger.
#[derive(Debug, Clone)]
pub(crate) struct RedundantKeyCheck {
    pub(crate) line: usize,
    /// What the check is about, without a line, so that it has the same key at another commit.
    pub(crate) subject: String,
    pub(crate) evidence: String,
}

/// The key proofs of one file.
#[derive(Default)]
pub(crate) struct KeyGuarantees<'t> {
    binders: Binders<'t>,
}

impl<'t> KeyGuarantees<'t> {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Whether `call` is a join on a readable key that provably cannot repeat a row of the
    /// side it keeps, so that it needs no `validate=`. A left join keeps the rows of the left
    /// side, which a unique right key leaves as they are. A right join mirrors that. Any other
    /// join needs both keys proven unique.
    pub(crate) fn join_keys_proven(&self, call: &Node<'t>) -> bool {
        let Some(statement) = names::statement_around(call.clone()) else {
            return false;
        };
        let Some(site) = join_site(call, &|node| self.names_at(node, &statement)) else {
            return false;
        };
        let unique_on = |value: &Node<'t>| {
            self.of_value(value, &statement, 0)
                .iter()
                .any(|proof| proof.covers(&site.key, Strength::AmongPresentKeys))
        };
        if site.unread_validation {
            return false;
        }
        match site.how.as_str() {
            "left" => unique_on(&site.right),
            "right" => unique_on(&site.left),
            _ => unique_on(&site.left) && unique_on(&site.right),
        }
    }

    /// Every runtime check of `root` that repeats a guarantee: a `validate=` whose checked
    /// sides are proven, a standalone uniqueness test of a proven key, and a pandas
    /// `validate="many_to_many"`, which checks nothing and still scans both keys.
    pub(crate) fn redundant_checks(&self, root: &'t Root) -> Vec<RedundantKeyCheck> {
        let mut found = Vec::new();
        for node in root.root().dfs() {
            if let Some(check) = self.redundant_validation(&node) {
                found.push(check);
            } else if let Some(check) = self.redundant_test(&node) {
                found.push(check);
            }
        }
        found
    }

    fn redundant_validation(&self, call: &Node<'t>) -> Option<RedundantKeyCheck> {
        let statement = names::statement_around(call.clone())?;
        let site = join_site(call, &|node| self.names_at(node, &statement))?;
        let validation = site.validation?;
        let subject = format!(
            "{} on {}",
            site.right.text(),
            site.key.iter().cloned().collect::<Vec<_>>().join(", ")
        );
        if validation == Validation::ManyToMany {
            return site.is_merge.then(|| RedundantKeyCheck {
                line: line_of(call),
                subject: format!("many_to_many {subject}"),
                evidence: "`validate=\"many_to_many\"` accepts every join, and pandas still scans both keys for it. Remove the argument, or name the cardinality the data must have.".to_owned(),
            });
        }
        let proof_of = |value: &Node<'t>| {
            (self.of_value(value, &statement, 0).into_iter())
                .find(|proof| proof.covers(&site.key, Strength::AmongPresentKeys))
        };
        let mut proofs = Vec::new();
        if validation.checks_left() {
            proofs.push(format!("the left key by {}", proof_of(&site.left)?.proof()));
        }
        if validation.checks_right() {
            proofs.push(format!(
                "the right key by {}",
                proof_of(&site.right)?.proof()
            ));
        }
        Some(RedundantKeyCheck {
            line: line_of(call),
            subject: format!("validate {subject}"),
            evidence: format!(
                "`validate=` scans keys that are already unique: {}. Remove the argument when that proof is the one you rely on.",
                proofs.join(", and ")
            ),
        })
    }

    fn redundant_test(&self, node: &Node<'t>) -> Option<RedundantKeyCheck> {
        if node
            .parent()
            .is_some_and(|parent| key_test(&parent).is_some())
        {
            return None;
        }
        let test = key_test(node)?;
        let statement = names::statement_around(node.clone())?;
        let needed = match test.engine {
            Engine::Pandas => Strength::AmongPresentKeys,
            Engine::Polars => Strength::AllKeys,
        };
        let proof = (self.of_name(&statement, &test.name, 0).into_iter())
            .find(|proof| proof.covers(&test.key, needed))?;
        let key = test.key.iter().cloned().collect::<Vec<_>>().join(", ");
        Some(RedundantKeyCheck {
            line: line_of(node),
            subject: format!("test {} on {key}", test.name),
            evidence: format!(
                "`{}` scans a key that is already unique in `{}` by {}. Remove the check when that proof is the one you rely on.",
                one_line(&node.text()),
                test.name,
                proof.proof()
            ),
        })
    }

    /// The column names that `node` spells out, or that the name it is holds: a name that the
    /// nearest earlier statement of the function assigns a string or a list of strings, which
    /// nothing has changed since.
    fn names_at(&self, node: &Node<'t>, statement: &Node<'t>) -> Option<BTreeSet<String>> {
        if node.kind() != "identifier" {
            return column_names(node);
        }
        let name = node.text();
        let Binding::Assigned(Some(value)) = self.binders.origin_before(statement, &name)?.binding
        else {
            return None;
        };
        let binder = names::statement_around(value.clone())?;
        let scope = scope_of(statement)?;
        let changed = changed_between(&scope, statement, &name, binder.range().end, Engine::Polars);
        column_names(&value).filter(|_| !changed)
    }

    /// The guarantees of the frame that `name` holds where `statement` starts.
    fn of_name(&self, statement: &Node<'t>, name: &str, depth: usize) -> Vec<KeyGuarantee> {
        if depth > PROOF_DEPTH {
            return Vec::new();
        }
        let Some(origin) = self.binders.origin_before(statement, name) else {
            return Vec::new();
        };
        let Some(scope) = scope_of(statement) else {
            return Vec::new();
        };
        let (mut proofs, bound_at) = match origin.binding {
            Binding::Assigned(Some(value)) => {
                let Some(binder) = names::statement_around(value.clone()) else {
                    return Vec::new();
                };
                let proofs = self.of_value(&value, &binder, depth + 1);
                (
                    proofs
                        .into_iter()
                        .map(|proof| (proof, binder.range().end))
                        .collect::<Vec<_>>(),
                    binder.range().end,
                )
            }
            Binding::Assigned(None) => return Vec::new(),
            Binding::Parameter(_) => (Vec::new(), scope.range().start),
        };
        for check in dominating_statements(statement, bound_at) {
            if let Some(proof) = stopping_check(&check, name) {
                proofs.push((proof, check.range().end));
            }
        }
        proofs
            .into_iter()
            .filter(|(proof, since)| {
                !changed_between(&scope, statement, name, *since, proof.engine)
            })
            .map(|(proof, _)| proof)
            .collect()
    }

    /// The guarantees of the frame that the expression `value` makes, where `statement` holds
    /// the expression.
    fn of_value(&self, value: &Node<'t>, statement: &Node<'t>, depth: usize) -> Vec<KeyGuarantee> {
        if depth > PROOF_DEPTH {
            return Vec::new();
        }
        match &*value.kind() {
            "parenthesized_expression" => value
                .named_children()
                .find(|child| child.kind() != "comment")
                .map_or_else(Vec::new, |inner| {
                    self.of_value(&inner, statement, depth + 1)
                }),
            "identifier" => self.of_name(statement, &value.text(), depth + 1),
            "subscript" => self.of_selection(value, statement, depth),
            "call" => self.of_call(value, statement, depth),
            _ => Vec::new(),
        }
    }

    /// A selection keeps a guarantee when it filters rows by a mask, or picks a list of
    /// columns that holds the whole key.
    fn of_selection(
        &self,
        selection: &Node<'t>,
        statement: &Node<'t>,
        depth: usize,
    ) -> Vec<KeyGuarantee> {
        let (Some(mut source), Some(index)) =
            (selection.field("value"), selection.field("subscript"))
        else {
            return Vec::new();
        };
        if source.kind() == "attribute" {
            let is_loc = source
                .field("attribute")
                .is_some_and(|attribute| attribute.text() == "loc");
            match source.field("object").filter(|_| is_loc) {
                Some(object) => source = object,
                None => return Vec::new(),
            }
        }
        let proofs = self.of_value(&source, statement, depth + 1);
        if is_row_mask(&index) {
            return proofs;
        }
        let Some(columns) = column_names(&index).filter(|_| index.kind() == "list") else {
            return Vec::new();
        };
        (proofs.into_iter())
            .filter(|proof| proof.key.is_subset(&columns))
            .collect()
    }

    fn of_call(&self, call: &Node<'t>, statement: &Node<'t>, depth: usize) -> Vec<KeyGuarantee> {
        if let Some(proof) = self.of_join(call, statement, depth) {
            return proof;
        }
        let Some((receiver, method)) = method_call(call) else {
            return Vec::new();
        };
        if passes_inplace(call) {
            return Vec::new();
        }
        let kept = || self.of_value(&receiver, statement, depth + 1);
        let names: Resolver<'_, 't> = &|node| self.names_at(node, statement);
        match method.as_str() {
            "drop_duplicates" | "unique" => {
                let (engine, operation) = if method == "unique" {
                    (Engine::Polars, "unique")
                } else {
                    (Engine::Pandas, "drop_duplicates")
                };
                let mut proofs = kept();
                if let Some(key) = key_argument(call, "subset", names) {
                    proofs.push(KeyGuarantee::established(key, engine, call, operation));
                }
                proofs
            }
            "reset_index" => match aggregated_group_key(&receiver, names) {
                Some((key, Engine::Pandas, false))
                    if syntax::keyword_arg(call, "drop").is_none() =>
                {
                    vec![KeyGuarantee::established(
                        key,
                        Engine::Pandas,
                        call,
                        "groupby",
                    )]
                }
                _ => kept(),
            },
            aggregator if GROUP_AGGREGATORS.contains(&aggregator) => {
                match grouping_key(&receiver, names) {
                    Some((key, Engine::Polars, _)) => {
                        vec![KeyGuarantee::established(
                            key,
                            Engine::Polars,
                            call,
                            "group_by",
                        )]
                    }
                    Some((key, Engine::Pandas, true)) => {
                        vec![KeyGuarantee::established(
                            key,
                            Engine::Pandas,
                            call,
                            "groupby",
                        )]
                    }
                    _ => Vec::new(),
                }
            }
            "filter" => (kept().into_iter())
                .filter(|proof| proof.engine == Engine::Polars)
                .collect(),
            "assign" | "with_columns" => {
                let Some(written) = keyword_names(call) else {
                    return Vec::new();
                };
                (kept().into_iter())
                    .filter(|proof| proof.key.is_disjoint(&written))
                    .collect()
            }
            "rename" => {
                let Some(renamed) = renamed_columns(call) else {
                    return Vec::new();
                };
                (kept().into_iter())
                    .filter(|proof| proof.key.is_disjoint(&renamed))
                    .collect()
            }
            "drop" => {
                let Some(dropped) = key_argument(call, "columns", names) else {
                    return Vec::new();
                };
                (kept().into_iter())
                    .filter(|proof| proof.key.is_disjoint(&dropped))
                    .collect()
            }
            "select" => {
                let Some(columns) = positional_names(call, names) else {
                    return Vec::new();
                };
                (kept().into_iter())
                    .filter(|proof| proof.key.is_subset(&columns))
                    .collect()
            }
            preserver if ROW_PRESERVERS.contains(&preserver) => kept(),
            _ => Vec::new(),
        }
    }

    /// The guarantee of a join result, or `None` when `call` is no join this module reads.
    ///
    /// The result is unique on the join key when each side is unique on it, by a proof or
    /// because `validate=` checks that side when the join runs. A semi or anti join filters
    /// the rows of the left side, so it keeps the guarantees of the left side.
    fn of_join(
        &self,
        call: &Node<'t>,
        statement: &Node<'t>,
        depth: usize,
    ) -> Option<Vec<KeyGuarantee>> {
        let site = join_site(call, &|node| self.names_at(node, statement))?;
        let left = self.of_value(&site.left, statement, depth + 1);
        if matches!(site.how.as_str(), "semi" | "anti" | "left_anti") {
            return Some(left);
        }
        if site.how == "cross" || site.unread_validation {
            return Some(Vec::new());
        }
        let right = self.of_value(&site.right, statement, depth + 1);
        let covering = |proofs: &[KeyGuarantee]| {
            (proofs.iter())
                .find(|proof| proof.covers(&site.key, Strength::AmongPresentKeys))
                .cloned()
        };
        let (left_proof, right_proof) = (covering(&left), covering(&right));
        let validated = site.validation;
        let left_checked = validated.is_some_and(Validation::checks_left);
        let right_checked = validated.is_some_and(Validation::checks_right);
        if !(left_checked || left_proof.is_some()) || !(right_checked || right_proof.is_some()) {
            return Some(Vec::new());
        }
        let engine = (left_proof.iter().chain(&right_proof))
            .map(|proof| proof.engine)
            .next()
            .unwrap_or(if site.is_merge {
                Engine::Pandas
            } else {
                Engine::Polars
            });
        let mut steps: Vec<ProofStep> = (left_proof.iter().chain(&right_proof))
            .flat_map(|proof| proof.steps.clone())
            .collect();
        steps.push(ProofStep {
            line: line_of(call),
            operation: if validated.is_some() {
                "validated join"
            } else {
                "join of unique keys"
            },
        });
        Some(vec![KeyGuarantee {
            key: site.key,
            engine,
            strength: match engine {
                Engine::Pandas => Strength::AllKeys,
                Engine::Polars => Strength::AmongPresentKeys,
            },
            steps,
        }])
    }
}

/// The 1-based line where `node` starts.
fn line_of(node: &Node<'_>) -> usize {
    node.start_pos().line() + 1
}

/// `text` on one line, for a message.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The function around `statement`, or the module when no function holds it.
fn scope_of<'t>(statement: &Node<'t>) -> Option<Node<'t>> {
    let mut scope = None;
    for ancestor in statement.ancestors() {
        if ancestor.kind() == "function_definition" {
            return Some(ancestor);
        }
        scope = Some(ancestor);
    }
    scope
}

/// The receiver and the name of the method that `call` calls, as `df` and `merge` for
/// `df.merge(...)`.
fn method_call<'t>(call: &Node<'t>) -> Option<(Node<'t>, String)> {
    if call.kind() != "call" {
        return None;
    }
    let function = call.field("function")?;
    if function.kind() != "attribute" {
        return None;
    }
    Some((
        function.field("object")?,
        function.field("attribute")?.text().into_owned(),
    ))
}

/// The arguments that `call` passes by position.
fn positional<'t>(call: &Node<'t>) -> Vec<Node<'t>> {
    call.field("arguments")
        .filter(|list| list.kind() == "argument_list")
        .map_or_else(Vec::new, |list| {
            list.named_children()
                .filter(|argument| {
                    !matches!(
                        &*argument.kind(),
                        "comment" | "keyword_argument" | "dictionary_splat" | "list_splat"
                    )
                })
                .collect()
        })
}

/// Whether `call` passes `**options`, which can hold any keyword.
fn passes_splat(call: &Node<'_>) -> bool {
    call.field("arguments").is_some_and(|list| {
        list.named_children()
            .any(|argument| matches!(&*argument.kind(), "dictionary_splat" | "list_splat"))
    })
}

/// Whether `call` may change its receiver in place.
fn passes_inplace(call: &Node<'_>) -> bool {
    passes_splat(call)
        || syntax::keyword_arg(call, "inplace").is_some_and(|value| value.text() != "False")
}

/// The column names that `node` spells out: one string, or a list or tuple of strings.
fn column_names(node: &Node<'_>) -> Option<BTreeSet<String>> {
    match &*node.kind() {
        "string" => syntax::string_literal(node).map(|name| BTreeSet::from([name])),
        "list" | "tuple" => {
            let names: Option<BTreeSet<String>> = node
                .named_children()
                .filter(|child| child.kind() != "comment")
                .map(|child| syntax::string_literal(&child))
                .collect();
            names.filter(|names| !names.is_empty())
        }
        _ => None,
    }
}

/// The key that `call` names by the keyword `keyword` or by its first argument.
fn key_argument<'t>(
    call: &Node<'t>,
    keyword: &str,
    names: Resolver<'_, 't>,
) -> Option<BTreeSet<String>> {
    if passes_splat(call) {
        return None;
    }
    match syntax::keyword_arg(call, keyword) {
        Some(value) => names(&value),
        None => names(positional(call).first()?),
    }
}

/// The column names that `call` passes by position, each a string or a list of strings.
/// `None` when an argument is anything else, or when a keyword could add a column.
fn positional_names<'t>(call: &Node<'t>, names: Resolver<'_, 't>) -> Option<BTreeSet<String>> {
    let passes_keyword = call.field("arguments").is_some_and(|list| {
        list.named_children()
            .any(|argument| argument.kind() == "keyword_argument")
    });
    if passes_splat(call) || passes_keyword {
        return None;
    }
    let mut all = BTreeSet::new();
    for argument in positional(call) {
        all.extend(names(&argument)?);
    }
    (!all.is_empty()).then_some(all)
}

/// The names of the keywords that `call` passes. `None` when it also passes an argument by
/// position or `**options`, which may write a column this module cannot name.
fn keyword_names(call: &Node<'_>) -> Option<BTreeSet<String>> {
    let list = call.field("arguments")?;
    let mut names = BTreeSet::new();
    for argument in list.named_children() {
        match &*argument.kind() {
            "comment" => {}
            "keyword_argument" => {
                names.insert(argument.field("name")?.text().into_owned());
            }
            _ => return None,
        }
    }
    Some(names)
}

/// Every old and new name of `rename(columns={...})` or Polars `rename({...})`. `None` when
/// the mapping is not a dictionary of strings.
fn renamed_columns(call: &Node<'_>) -> Option<BTreeSet<String>> {
    if passes_splat(call) {
        return None;
    }
    let mapping =
        syntax::keyword_arg(call, "columns").or_else(|| positional(call).into_iter().next())?;
    if mapping.kind() != "dictionary" {
        return None;
    }
    let mut names = BTreeSet::new();
    for pair in mapping.named_children() {
        match &*pair.kind() {
            "comment" => {}
            "pair" => {
                names.insert(syntax::string_literal(&pair.field("key")?)?);
                names.insert(syntax::string_literal(&pair.field("value")?)?);
            }
            _ => return None,
        }
    }
    Some(names)
}

/// The group key of `aggregate` when it is an aggregation of a grouping, such as
/// `frame.groupby(key)["v"].sum()`, with the engine and whether the key is kept as columns.
fn aggregated_group_key<'t>(
    aggregate: &Node<'t>,
    names: Resolver<'_, 't>,
) -> Option<(BTreeSet<String>, Engine, bool)> {
    let (grouped, method) = method_call(aggregate)?;
    grouping_key(&grouped, names).filter(|_| GROUP_AGGREGATORS.contains(&method.as_str()))
}

/// The group key when `grouped` is the grouping that an aggregation is called on:
/// `frame.groupby(key)`, with any column selection after it, or `frame.group_by(key)`.
fn grouping_key<'t>(
    grouped: &Node<'t>,
    names: Resolver<'_, 't>,
) -> Option<(BTreeSet<String>, Engine, bool)> {
    let mut grouping = grouped.clone();
    while grouping.kind() == "subscript" {
        grouping = grouping.field("value")?;
    }
    let (_, method) = method_call(&grouping)?;
    if passes_splat(&grouping) {
        return None;
    }
    match method.as_str() {
        "groupby" => {
            let unreadable = ["level", "axis"]
                .iter()
                .any(|keyword| syntax::keyword_arg(&grouping, keyword).is_some());
            let key = key_argument(&grouping, "by", names).filter(|_| !unreadable)?;
            let as_columns = syntax::keyword_arg(&grouping, "as_index")
                .is_some_and(|value| value.text() == "False");
            Some((key, Engine::Pandas, as_columns))
        }
        "group_by" => {
            let key = positional_names(&grouping, names)?;
            Some((key, Engine::Polars, true))
        }
        _ => None,
    }
}

/// What `call` says when it is `left.merge(right, on=key)`, `pd.merge(left, right, on=key)` or
/// `left.join(right, on=key)` with a key this module can read.
fn join_site<'t>(call: &Node<'t>, names: Resolver<'_, 't>) -> Option<JoinSite<'t>> {
    let (receiver, method) = method_call(call)?;
    if !matches!(method.as_str(), "merge" | "join") || passes_splat(call) {
        return None;
    }
    let mut passed = positional(call).into_iter();
    let library_function = method == "merge" && matches!(&*receiver.text(), "pd" | "pandas");
    let left = if library_function {
        syntax::keyword_arg(call, "left").or_else(|| passed.next())?
    } else {
        receiver
    };
    let right = ["right", "other"]
        .iter()
        .find_map(|keyword| syntax::keyword_arg(call, keyword))
        .or_else(|| passed.next())?;
    let key = names(&syntax::keyword_arg(call, "on")?)?;
    let validate = syntax::keyword_arg(call, "validate");
    let validation = validate
        .as_ref()
        .and_then(syntax::string_literal)
        .and_then(|text| Validation::of(&text));
    let how = syntax::keyword_arg(call, "how");
    Some(JoinSite {
        left,
        right,
        key,
        validation,
        unread_validation: validate.is_some() && validation.is_none(),
        how: match how {
            Some(value) => syntax::string_literal(&value).unwrap_or_else(|| "unread".to_owned()),
            None => "inner".to_owned(),
        },
        is_merge: method == "merge",
    })
}

/// Whether `index` selects rows by a boolean mask: a comparison, masks joined by `&` or `|`,
/// a negated mask, or a call of a method that returns a mask.
fn is_row_mask(index: &Node<'_>) -> bool {
    match &*index.kind() {
        "comparison_operator" => true,
        "parenthesized_expression" => index.named_children().any(|inner| is_row_mask(&inner)),
        "unary_operator" => index.text().starts_with('~'),
        "binary_operator" => index
            .field("operator")
            .is_some_and(|operator| matches!(&*operator.text(), "&" | "|")),
        "call" => {
            method_call(index).is_some_and(|(_, method)| MASK_METHODS.contains(&method.as_str()))
        }
        _ => false,
    }
}

/// The key that `selected` picks from the name it starts at: `df` and `k` for `df["k"]`.
fn selected_key(selected: &Node<'_>) -> Option<(String, BTreeSet<String>)> {
    if selected.kind() != "subscript" {
        return None;
    }
    let name = selected
        .field("value")
        .filter(|value| value.kind() == "identifier")?;
    let key = column_names(&selected.field("subscript")?)?;
    Some((name.text().into_owned(), key))
}

/// The name and key of `frame.duplicated(key)` or `frame["k"].duplicated()`, with the engine.
fn duplicate_mask(call: &Node<'_>) -> Option<(String, BTreeSet<String>, Engine)> {
    let (receiver, method) = method_call(call)?;
    let engine = match method.as_str() {
        "duplicated" => Engine::Pandas,
        "is_duplicated" => Engine::Polars,
        _ => return None,
    };
    if let Some((name, key)) = selected_key(&receiver) {
        return Some((name, key, engine));
    }
    let key = key_argument(call, "subset", &|node| column_names(node))?;
    (receiver.kind() == "identifier").then(|| (receiver.text().into_owned(), key, engine))
}

/// The uniqueness test that `node` is, when it is one of these.
///
/// - `df["k"].is_unique`
/// - `df["k"].duplicated().any()`, `df.duplicated("k").any()` and the Polars `is_duplicated`
/// - `df["k"].n_unique() == df.height` and `== len(df)`
/// - `not` in front of any of them
fn key_test(node: &Node<'_>) -> Option<KeyTest> {
    match &*node.kind() {
        "not_operator" => {
            let mut test = key_test(&node.field("argument")?)?;
            test.true_when_unique = !test.true_when_unique;
            Some(test)
        }
        "parenthesized_expression" => {
            let mut inner = node
                .named_children()
                .filter(|child| child.kind() != "comment");
            key_test(&inner.next()?).filter(|_| inner.next().is_none())
        }
        "attribute" => {
            let is_unique = node
                .field("attribute")
                .is_some_and(|attribute| attribute.text() == "is_unique");
            let called = node.parent().is_some_and(|parent| parent.kind() == "call");
            let (name, key) =
                selected_key(&node.field("object")?).filter(|_| is_unique && !called)?;
            Some(KeyTest {
                name,
                key,
                true_when_unique: true,
                engine: Engine::Pandas,
            })
        }
        "call" => {
            let (receiver, method) = method_call(node)?;
            let (name, key, engine) = duplicate_mask(&receiver).filter(|_| method == "any")?;
            Some(KeyTest {
                name,
                key,
                true_when_unique: false,
                engine,
            })
        }
        "comparison_operator" => {
            let mut sides = node
                .named_children()
                .filter(|child| child.kind() != "comment");
            let (first, second) = (sides.next()?, sides.next()?);
            if sides.next().is_some() || !node.text().contains("==") {
                return None;
            }
            distinct_count_test(&first, &second).or_else(|| distinct_count_test(&second, &first))
        }
        _ => None,
    }
}

/// The test `df["k"].n_unique() == df.height`, with `counted` the count of distinct keys and
/// `rows` the count of rows of the same name.
fn distinct_count_test(counted: &Node<'_>, rows: &Node<'_>) -> Option<KeyTest> {
    let (receiver, method) = method_call(counted)?;
    let engine = match method.as_str() {
        "n_unique" => Engine::Polars,
        "nunique" => Engine::Pandas,
        _ => return None,
    };
    let (name, key) = selected_key(&receiver)?;
    let rows_text = one_line(&rows.text());
    let counts_rows = rows_text == format!("{name}.height")
        || rows_text == format!("len({name})")
        || rows_text == format!("{name}.shape[0]");
    counts_rows.then_some(KeyTest {
        name,
        key,
        true_when_unique: true,
        engine,
    })
}

/// The statements that always run before `statement` and start after byte `since`: the ones
/// before it in its block, and the ones before each statement that holds it.
fn dominating_statements<'t>(statement: &Node<'t>, since: usize) -> Vec<Node<'t>> {
    let mut found = Vec::new();
    let mut current = statement.clone();
    loop {
        for earlier in current.prev_all() {
            if earlier.range().start < since {
                return found;
            }
            found.push(earlier);
        }
        let Some(owner) = current.parent().and_then(|block| block.parent()) else {
            return found;
        };
        if owner.kind() == "function_definition" || owner.range().start < since {
            return found;
        }
        let Some(outer) = names::statement_around(owner) else {
            return found;
        };
        current = outer;
    }
}

/// The guarantee that `statement` leaves for `name` when it stops the program on a duplicate
/// key: `assert` of a uniqueness test, or `if` of a duplicate test whose body starts with
/// `raise`.
fn stopping_check(statement: &Node<'_>, name: &str) -> Option<KeyGuarantee> {
    let (test, operation) = match &*statement.kind() {
        "assert_statement" => {
            let test = key_test(&statement.named_children().next()?)?;
            (test.true_when_unique.then_some(test)?, "assert")
        }
        "if_statement" => {
            let test = key_test(&statement.field("condition")?)?;
            let raises = statement
                .field("consequence")?
                .named_children()
                .find(|child| child.kind() != "comment")
                .is_some_and(|first| first.kind() == "raise_statement");
            (
                (raises && !test.true_when_unique).then_some(test)?,
                "raise on duplicates",
            )
        }
        _ => return None,
    };
    (test.name == name)
        .then(|| KeyGuarantee::established(test.key, test.engine, statement, operation))
}

/// Whether the frame that `name` holds may have changed between byte `since` and `statement`.
///
/// It may have changed when the code between writes into the frame, deletes from it, calls a
/// method that works in place, or, for pandas, passes the frame to a call that is not known to
/// only read it. When a loop holds `statement` and starts after `since`, the whole loop counts
/// as between, because a later line of the loop runs before the next pass.
fn changed_between(
    scope: &Node<'_>,
    statement: &Node<'_>,
    name: &str,
    since: usize,
    engine: Engine,
) -> bool {
    let until = statement.range().start;
    let loops: Vec<_> = statement
        .ancestors()
        .filter(|ancestor| matches!(&*ancestor.kind(), "for_statement" | "while_statement"))
        .map(|ancestor| ancestor.range())
        .filter(|range| range.start >= since)
        .collect();
    scope.dfs().any(|node| {
        if node.kind() != "identifier" || node.text() != name {
            return false;
        }
        let at = node.range().start;
        let between = (since..until).contains(&at) || loops.iter().any(|range| range.contains(&at));
        between && changes_frame(&node, engine)
    })
}

/// Whether the use of a frame at `usage` may change the frame.
fn changes_frame(usage: &Node<'_>, engine: Engine) -> bool {
    let at = usage.range();
    for ancestor in usage.ancestors() {
        match &*ancestor.kind() {
            "assignment" | "augmented_assignment" => {
                return ancestor.field("left").is_some_and(|left| {
                    left.range().start <= at.start && at.end <= left.range().end
                });
            }
            "delete_statement" => return true,
            "block" | "module" => break,
            _ => {}
        }
    }
    let Some(parent) = usage.parent() else {
        return false;
    };
    match &*parent.kind() {
        "attribute" => {
            let Some(call) = parent.parent().filter(|call| call.kind() == "call") else {
                return false;
            };
            let method = parent
                .field("attribute")
                .map(|attribute| attribute.text().into_owned())
                .unwrap_or_default();
            passes_inplace(&call) || RECEIVER_MUTATORS.contains(&method.as_str())
        }
        "argument_list" | "keyword_argument" => {
            if engine == Engine::Polars {
                return false;
            }
            let call = if parent.kind() == "keyword_argument" {
                parent.parent().and_then(|list| list.parent())
            } else {
                parent.parent()
            };
            let callee = call
                .and_then(|call| call.field("function"))
                .map(|function| match function.field("attribute") {
                    Some(attribute) => attribute.text().into_owned(),
                    None => function.text().into_owned(),
                })
                .unwrap_or_default();
            !READ_ONLY_CALLEES.contains(&callee.as_str())
        }
        _ => false,
    }
}
