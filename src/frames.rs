//! Which names of a Python file hold a pandas frame, as far as the file itself proves it.
//!
//! A rule about the shape of frame code, such as `df["x"] = ...`, matches code that a dict, a
//! list and an array share. `metadata.frame` keeps such a match only when this module
//! proves that the name holds a frame, and `metadata.frameScript` only for a module that builds
//! its frames in statements at its top.
//!
//! A name holds a frame when its nearest earlier assignment gives it one, or when it is a
//! parameter annotated `pd.DataFrame`. A value is a frame when it is one of the following:
//!
//! - a call of pandas that returns a frame, such as `pd.read_parquet(...)` or `pd.DataFrame(...)`
//! - a method of a frame that returns a frame, such as `df.dropna()`, without `inplace=`
//! - a selection of rows or of a list of columns from a frame, such as `df[df["a"] > 0]`
//! - a name that holds a frame
//!
//! Anything else is not proven, and so is a name that a loop, a branch or an import binds.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use serde::Deserialize;

use crate::names::{self, Binders, Binding, LibraryNames};
use crate::syntax::{self, Node, Root};

/// The name pandas is imported by. A constructor or an annotation must start at such an import.
const PANDAS: &str = "pandas";

/// Functions of pandas that read a file or a table into a frame.
const READERS: [&str; 17] = [
    "read_clipboard",
    "read_csv",
    "read_excel",
    "read_feather",
    "read_fwf",
    "read_gbq",
    "read_json",
    "read_orc",
    "read_parquet",
    "read_sas",
    "read_spss",
    "read_sql",
    "read_sql_query",
    "read_sql_table",
    "read_stata",
    "read_table",
    "read_xml",
];

/// Arguments that make a reader return something other than one frame: an iterator of chunks,
/// a dict of sheets or a Series.
const NOT_ONE_FRAME: [&str; 5] = ["chunksize", "iterator", "sheet_name", "squeeze", "typ"];

/// Other functions of pandas that always return a frame.
const MAKERS: [&str; 13] = [
    "DataFrame",
    "DataFrame.from_dict",
    "DataFrame.from_records",
    "crosstab",
    "get_dummies",
    "json_normalize",
    "melt",
    "merge",
    "merge_asof",
    "merge_ordered",
    "pivot",
    "pivot_table",
    "wide_to_long",
];

/// The function of pandas that joins frames and Series, which makes a frame from some parts.
const CONCAT: &str = "concat";

/// Methods of a frame that return a frame, unless the call passes `inplace=`.
const FRAME_METHODS: [&str; 55] = [
    "abs",
    "add_prefix",
    "add_suffix",
    "asfreq",
    "assign",
    "astype",
    "bfill",
    "clip",
    "convert_dtypes",
    "copy",
    "cummax",
    "cummin",
    "cumprod",
    "cumsum",
    "diff",
    "drop",
    "drop_duplicates",
    "droplevel",
    "dropna",
    "explode",
    "ffill",
    "fillna",
    "filter",
    "head",
    "infer_objects",
    "interpolate",
    "join",
    "mask",
    "melt",
    "merge",
    "nlargest",
    "nsmallest",
    "pct_change",
    "pivot",
    "pivot_table",
    "query",
    "rank",
    "reindex",
    "rename",
    "rename_axis",
    "reorder_levels",
    "replace",
    "reset_index",
    "round",
    "sample",
    "select_dtypes",
    "set_axis",
    "set_index",
    "shift",
    "sort_index",
    "sort_values",
    "swaplevel",
    "tail",
    "truncate",
    "where",
];

/// Methods of a column that return one True or False for each row.
const MASK_METHODS: [&str; 18] = [
    "between",
    "contains",
    "duplicated",
    "endswith",
    "eq",
    "fullmatch",
    "ge",
    "gt",
    "isin",
    "isna",
    "isnull",
    "le",
    "lt",
    "match",
    "ne",
    "notna",
    "notnull",
    "startswith",
];

/// Where a name that `metadata.frame` asks about must get its frame from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Role {
    /// From a parameter or from an assignment.
    Any,
    /// From a parameter of the function around the use, which nothing binds again before the
    /// use. The frame is then the one the caller passed.
    Parameter,
    /// Any expression whose every value the file shows is a `DataFrame`.
    Frame,
    /// Any expression whose every value the file shows is a `DataFrame` or a `Series`.
    Pandas,
    /// Any expression whose every value the file shows is a `Series` or an `Index`.
    Vector,
    /// A name of a function or module that holds a `DataFrame` it made itself, which no other
    /// name, container, closure or lazy pandas object can reach before the use. Writing to it
    /// in place and binding the name to a new frame then look the same to the rest of the code.
    Owned,
}

/// What every value of an expression is, as far as the file proves it. `None` stands for an
/// expression with no value yet while a loop is followed round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Frame,
    Series,
    /// A `DataFrame` or a `Series`.
    Pandas,
    Index,
    /// A `GroupBy`, `Resampler` or window of a `DataFrame` or a `Series`.
    Grouped,
    Unknown,
}

impl Kind {
    fn is_pandas(self) -> bool {
        matches!(self, Self::Frame | Self::Series | Self::Pandas)
    }
}

/// The kind that a value has when it has one of the kinds `a` or `b`.
fn join(a: Option<Kind>, b: Option<Kind>) -> Option<Kind> {
    match (a, b) {
        (None, other) | (other, None) => other,
        (Some(a), Some(b)) if a == b => Some(a),
        (Some(a), Some(b)) if a.is_pandas() && b.is_pandas() => Some(Kind::Pandas),
        _ => Some(Kind::Unknown),
    }
}

/// How many values one proof may look at before it gives up as unproven.
const KIND_BUDGET: usize = 4000;

/// How many times a loop is followed round before its names count as unproven.
const KIND_ROUNDS: usize = 6;

/// Methods that `DataFrame` and `Series` both have and that return an object of the receiver's
/// own kind, unless the call passes `inplace=`.
const SAME_KIND_METHODS: [&str; 44] = [
    "abs",
    "add_prefix",
    "add_suffix",
    "asfreq",
    "astype",
    "bfill",
    "clip",
    "convert_dtypes",
    "copy",
    "cummax",
    "cummin",
    "cumprod",
    "cumsum",
    "diff",
    "drop",
    "drop_duplicates",
    "droplevel",
    "dropna",
    "ffill",
    "fillna",
    "head",
    "infer_objects",
    "interpolate",
    "mask",
    "pct_change",
    "rank",
    "reindex",
    "rename",
    "rename_axis",
    "reorder_levels",
    "replace",
    "round",
    "sample",
    "set_axis",
    "shift",
    "sort_index",
    "sort_values",
    "swaplevel",
    "tail",
    "truncate",
    "tz_convert",
    "tz_localize",
    "where",
    "explode",
];

/// Methods that only a `DataFrame` has and that return a `DataFrame`.
const FRAME_ONLY_METHODS: [&str; 9] = [
    "assign",
    "join",
    "melt",
    "merge",
    "pivot",
    "pivot_table",
    "query",
    "select_dtypes",
    "set_index",
];

/// Methods of a `DataFrame` or a `Series` that return a `GroupBy`, `Resampler` or window.
const GROUPING_METHODS: [&str; 5] = ["ewm", "expanding", "groupby", "resample", "rolling"];

/// Methods of a `GroupBy`, `Resampler` or window that return a `DataFrame` or a `Series`.
const GROUPED_RESULTS: [&str; 24] = [
    "agg",
    "aggregate",
    "bfill",
    "count",
    "cummax",
    "cummin",
    "cumprod",
    "cumsum",
    "ffill",
    "first",
    "last",
    "max",
    "mean",
    "median",
    "min",
    "nunique",
    "ohlc",
    "prod",
    "quantile",
    "sem",
    "size",
    "std",
    "sum",
    "var",
];

/// Methods of an `Index` that return an `Index`.
const INDEX_METHODS: [&str; 4] = ["copy", "drop_duplicates", "dropna", "unique"];

/// Attributes of a `DataFrame` that hold a reference to it, so that writing to the frame in
/// place shows through them.
const LAZY_ATTRIBUTES: [&str; 11] = [
    "ewm",
    "expanding",
    "groupby",
    "items",
    "iteritems",
    "iterrows",
    "itertuples",
    "plot",
    "resample",
    "rolling",
    "__iter__",
];

/// Attributes that hand a `DataFrame` itself, or state it shares, to other code.
const LEAKING_ATTRIBUTES: [&str; 5] = ["__dict__", "attrs", "flags", "pipe", "style"];

/// Attributes that select from a `DataFrame` only when they are indexed at once.
const INDEXERS: [&str; 4] = ["at", "iat", "iloc", "loc"];

/// Attributes of a `DataFrame` that hold data and no method.
const DATA_ATTRIBUTES: [&str; 10] = [
    "T", "axes", "columns", "dtypes", "empty", "index", "ndim", "shape", "size", "values",
];

/// Builtins that read a value and keep no reference to it.
const READING_BUILTINS: [&str; 8] = [
    "bool",
    "display",
    "isinstance",
    "len",
    "print",
    "repr",
    "str",
    "type",
];

/// What the code of a value proves about it.
enum Value {
    Frame,
    /// A frame when one of these names holds a frame where the statement of the value starts.
    FrameIf(Vec<String>),
    Unknown,
}

/// The frame proofs of one file. A name asked about once at a statement is not followed again.
pub(crate) struct Frames<'t> {
    /// Whether a name holds a frame where a statement starts, by the statement's node and the
    /// name.
    known: RefCell<HashMap<(usize, String), bool>>,
    /// The names of the file that an import of pandas binds.
    pandas: LibraryNames<'t>,
    /// The statements of the file that bind a name.
    binders: Binders<'t>,
    /// The kind of a name where a statement starts, by the statement's node and the name, once
    /// it no longer depends on a loop that is being followed round.
    kinds: RefCell<HashMap<(usize, String), Option<Kind>>>,
    /// The kinds assumed for the names whose proof is under way, so that a loop that binds a
    /// name from itself is followed round until its kind settles.
    assumed: RefCell<HashMap<(usize, String), Option<Kind>>>,
    /// How many times a proof has read an assumed kind.
    assumed_reads: Cell<usize>,
    /// How many more values the current proof may look at.
    budget: Cell<usize>,
}

impl<'t> Frames<'t> {
    pub(crate) fn new() -> Self {
        Self {
            known: RefCell::new(HashMap::new()),
            pandas: LibraryNames::new(PANDAS),
            binders: Binders::default(),
            kinds: RefCell::new(HashMap::new()),
            assumed: RefCell::new(HashMap::new()),
            assumed_reads: Cell::new(0),
            budget: Cell::new(0),
        }
    }

    /// Whether the name at `usage` holds a frame, with the origin that `role` asks for, where
    /// the statement around it starts. The statement may assign the name again, as
    /// `df = df[df["a"] > 0]` does.
    pub(crate) fn holds(&self, usage: &Node<'t>, role: Role) -> bool {
        let Some(statement) = names::statement_around(usage.clone()) else {
            return false;
        };
        match role {
            Role::Frame => return self.kind_at(usage, &statement) == Some(Kind::Frame),
            Role::Pandas => {
                return self.kind_at(usage, &statement).is_some_and(Kind::is_pandas);
            }
            Role::Vector => {
                return matches!(
                    self.kind_at(usage, &statement),
                    Some(Kind::Series | Kind::Index)
                );
            }
            Role::Owned => return self.is_owned(usage, &statement),
            Role::Any | Role::Parameter => {}
        }
        if usage.kind() != "identifier" {
            return false;
        }
        let name = usage.text();
        match role {
            Role::Any => self.is_frame(&statement, &name),
            Role::Parameter => {
                (self.binders.origin_before(&statement, &name)).is_some_and(|origin| {
                    matches!(origin.binding, Binding::Parameter(_))
                        && origin
                            .annotation
                            .is_some_and(|hint| self.is_frame_type(&hint))
                })
            }
            Role::Frame | Role::Pandas | Role::Vector | Role::Owned => false,
        }
    }

    /// The kind of every value of the expression `usage`, which `statement` holds.
    fn kind_at(&self, usage: &Node<'t>, statement: &Node<'t>) -> Option<Kind> {
        self.budget.set(KIND_BUDGET);
        self.value_kind(usage, statement)
    }

    /// Whether the budget of the current proof still allows one more value.
    fn spend(&self) -> bool {
        let left = self.budget.get();
        self.budget.set(left.saturating_sub(1));
        left > 0
    }

    /// The kind of `name` where `statement` starts. A loop that binds the name from itself is
    /// followed round, from no value, until the kind stops changing.
    fn name_kind(&self, statement: &Node<'t>, name: &str) -> Option<Kind> {
        if !self.spend() {
            return Some(Kind::Unknown);
        }
        self.settle((statement.node_id(), name.to_owned()), || {
            self.reaching_kind(statement, name)
        })
    }

    /// The kind of `name` where `statement` starts, from every binding that can reach it.
    fn reaching_kind(&self, statement: &Node<'t>, name: &str) -> Option<Kind> {
        let mut statement = statement.clone();
        loop {
            if let Some(binder) = statement.prev_all().find(|earlier| binds(earlier, name)) {
                return self.binder_kind(&binder, name);
            }
            let Some(owner) = statement.parent().and_then(|block| block.parent()) else {
                return Some(Kind::Unknown);
            };
            if owner.kind() == "function_definition" {
                return Some(self.parameter_kind(&owner, name));
            }
            let Some(around) = names::statement_around(owner) else {
                return Some(Kind::Unknown);
            };
            if binds(&around, name) {
                return self.compound_kind(&around, name);
            }
            statement = around;
        }
    }

    /// The kind that the statement `binder` gives `name`: a plain assignment, or a compound
    /// statement whose every assignment to the name is plain.
    fn binder_kind(&self, binder: &Node<'t>, name: &str) -> Option<Kind> {
        if let Some(value) = plain_assignment(binder, name) {
            return self.assigned_kind(&value);
        }
        if matches!(
            &*binder.kind(),
            "for_statement" | "while_statement" | "if_statement" | "try_statement"
        ) {
            return self.compound_kind(binder, name);
        }
        Some(Kind::Unknown)
    }

    /// The kind of the value of a plain assignment, by its annotation or its value.
    fn assigned_kind(&self, assignment: &Node<'t>) -> Option<Kind> {
        if let Some(hint) = assignment.field("type") {
            return Some(self.type_kind(&hint));
        }
        let (Some(value), Some(statement)) = (
            assignment.field("right"),
            names::statement_around(assignment.clone()),
        ) else {
            return Some(Kind::Unknown);
        };
        self.value_kind(&value, &statement)
    }

    /// The kind of `name` after the compound statement `compound`, which binds it inside: the
    /// kind before it, or the kind of any assignment inside it.
    fn compound_kind(&self, compound: &Node<'t>, name: &str) -> Option<Kind> {
        let mut kind = self.reaching_kind(compound, name);
        for bound in compound
            .dfs()
            .filter(|node| node.kind() == "identifier" && node.text() == name)
            .filter(names::is_bound)
        {
            let Some(assignment) = bound.parent().filter(|parent| {
                parent.kind() == "assignment"
                    && parent
                        .field("left")
                        .is_some_and(|left| left.node_id() == bound.node_id())
                    && parent
                        .parent()
                        .is_some_and(|statement| statement.kind() == "expression_statement")
            }) else {
                return Some(Kind::Unknown);
            };
            if assignment
                .ancestors()
                .take_while(|around| around.node_id() != compound.node_id())
                .any(|around| is_scope(&around))
            {
                return Some(Kind::Unknown);
            }
            kind = join(kind, self.assigned_kind(&assignment));
            if kind == Some(Kind::Unknown) {
                break;
            }
        }
        kind
    }

    /// The kind of the parameter `name` of `function`, by its annotation.
    fn parameter_kind(&self, function: &Node<'t>, name: &str) -> Kind {
        let Some(parameters) = function.field("parameters") else {
            return Kind::Unknown;
        };
        parameters
            .children()
            .filter(|declared| {
                matches!(
                    &*declared.kind(),
                    "typed_parameter" | "typed_default_parameter"
                )
            })
            .find(|declared| {
                declared
                    .field("name")
                    .or_else(|| declared.child(0))
                    .is_some_and(|identifier| identifier.text() == name)
            })
            .and_then(|declared| declared.field("type"))
            .map_or(Kind::Unknown, |hint| self.type_kind(&hint))
    }

    /// The kind that the annotation `hint` names: `pd.DataFrame`, `pd.Series` or `pd.Index`.
    fn type_kind(&self, hint: &Node<'t>) -> Kind {
        let Some(named) = hint
            .named_children()
            .next()
            .filter(|_| hint.kind() == "type")
        else {
            return Kind::Unknown;
        };
        if !dotted_start(&named).is_some_and(|start| self.pandas.binds(&start)) {
            return Kind::Unknown;
        }
        let text = named.text();
        let last = text.rsplit('.').next().unwrap_or_default();
        match last {
            "DataFrame" => Kind::Frame,
            "Series" => Kind::Series,
            "Index" => Kind::Index,
            _ => Kind::Unknown,
        }
    }

    /// The kind of the expression `value`, which `statement` holds.
    fn value_kind(&self, value: &Node<'t>, statement: &Node<'t>) -> Option<Kind> {
        if !self.spend() {
            return Some(Kind::Unknown);
        }
        match &*value.kind() {
            "parenthesized_expression" => inner(value).map_or(Some(Kind::Unknown), |inner| {
                self.value_kind(&inner, statement)
            }),
            "identifier" => self.name_kind(statement, &value.text()),
            "call" => self.call_kind(value, statement),
            "subscript" => self.subscript_kind(value, statement),
            "attribute" => self.attribute_kind(value, statement),
            _ => Some(Kind::Unknown),
        }
    }

    /// The kind of what a call returns.
    fn call_kind(&self, call: &Node<'t>, statement: &Node<'t>) -> Option<Kind> {
        let Some(function) = call.field("function") else {
            return Some(Kind::Unknown);
        };
        if let Some(name) = self.pandas_name(&function) {
            return self.pandas_call_kind(&name, call, statement);
        }
        if function.kind() == "identifier" {
            return self.return_kind(&function, statement);
        }
        let (Some(receiver), Some(method)) =
            (function.field("object"), function.field("attribute"))
        else {
            return Some(Kind::Unknown);
        };
        let method = method.text();
        let receiver = self.value_kind(&receiver, statement)?;
        let returns_own = !passes(call, &["inplace"]);
        Some(match receiver {
            Kind::Frame | Kind::Series | Kind::Pandas => {
                if method == "reset_index" && returns_own {
                    let drop =
                        syntax::keyword_arg(call, "drop").is_some_and(|drop| drop.text() == "True");
                    if drop { receiver } else { Kind::Frame }
                } else if SAME_KIND_METHODS.contains(&&*method) && returns_own {
                    receiver
                } else if FRAME_ONLY_METHODS.contains(&&*method)
                    && returns_own
                    && receiver != Kind::Series
                {
                    Kind::Frame
                } else if GROUPING_METHODS.contains(&&*method) {
                    Kind::Grouped
                } else {
                    Kind::Unknown
                }
            }
            Kind::Grouped if GROUPED_RESULTS.contains(&&*method) => Kind::Pandas,
            Kind::Index if INDEX_METHODS.contains(&&*method) => Kind::Index,
            _ => Kind::Unknown,
        })
    }

    /// The name of the function of pandas that `function` is, as `read_csv` for
    /// `pd.read_csv`. `None` when the name does not start at an import of pandas.
    fn pandas_name(&self, function: &Node<'t>) -> Option<String> {
        let start = dotted_start(function)?;
        if !self.pandas.binds(&start) {
            return None;
        }
        let text = function.text();
        Some(
            text.split_once('.')
                .map_or(&*text, |(_, name)| name)
                .to_owned(),
        )
    }

    /// The kind that a call of the function `name` of pandas returns.
    fn pandas_call_kind(&self, name: &str, call: &Node<'t>, statement: &Node<'t>) -> Option<Kind> {
        match name {
            "Series" => Some(Kind::Series),
            "Index" => Some(Kind::Index),
            CONCAT => self.concat_kind(call, statement),
            _ if READERS.contains(&name) => Some(if passes(call, &NOT_ONE_FRAME) {
                Kind::Unknown
            } else {
                Kind::Frame
            }),
            _ if MAKERS.contains(&name) => Some(Kind::Frame),
            _ => Some(Kind::Unknown),
        }
    }

    /// The kind of `pd.concat(...)`: a `DataFrame` when it joins columns or a part is one, and
    /// otherwise a `DataFrame` or a `Series`.
    fn concat_kind(&self, call: &Node<'t>, statement: &Node<'t>) -> Option<Kind> {
        let axis = syntax::keyword_arg(call, "axis").map(|axis| axis.text().into_owned());
        if matches!(axis.as_deref(), Some("1" | "\"columns\"" | "'columns'")) {
            return Some(Kind::Frame);
        }
        let parts = syntax::keyword_arg(call, "objs").or_else(|| {
            (call.field("arguments")?.named_children())
                .find(|argument| !matches!(&*argument.kind(), "comment" | "keyword_argument"))
        });
        let Some(parts) = parts.filter(|parts| matches!(&*parts.kind(), "list" | "tuple")) else {
            return Some(Kind::Pandas);
        };
        let mut kinds = Vec::new();
        for part in parts.named_children() {
            kinds.push(self.value_kind(&part, statement)?);
        }
        Some(if kinds.contains(&Kind::Frame) {
            Kind::Frame
        } else if !kinds.is_empty() && kinds.iter().all(|kind| *kind == Kind::Series) {
            Kind::Series
        } else {
            Kind::Pandas
        })
    }

    /// The kind that a call of a function of the module returns: the kind of every value it
    /// returns. The function must be a plain `def` at the top of the module, which nothing else
    /// binds, that ends with `return` and does not yield.
    fn return_kind(&self, function: &Node<'t>, statement: &Node<'t>) -> Option<Kind> {
        let name = function.text();
        let Some(module) = statement.ancestors().last() else {
            return Some(Kind::Unknown);
        };
        let mut binders = module
            .dfs()
            .filter(|node| node.kind() == "identifier" && node.text() == name)
            .filter(|node| {
                names::is_bound(node)
                    || node.parent().is_some_and(|parent| {
                        matches!(&*parent.kind(), "function_definition" | "class_definition")
                            && parent
                                .field("name")
                                .is_some_and(|bound| bound.node_id() == node.node_id())
                    })
            });
        let (Some(bound), None) = (binders.next(), binders.next()) else {
            return Some(Kind::Unknown);
        };
        let Some(definition) = bound.parent().filter(|definition| {
            definition.kind() == "function_definition"
                && definition
                    .parent()
                    .is_some_and(|parent| parent.kind() == "module")
                && !definition.children().any(|child| child.text() == "async")
        }) else {
            return Some(Kind::Unknown);
        };
        let Some(body) = definition.field("body") else {
            return Some(Kind::Unknown);
        };
        let ends_with_return = body
            .named_children()
            .filter(|statement| statement.kind() != "comment")
            .last()
            .is_some_and(|last| last.kind() == "return_statement");
        let own = |node: &Node<'t>| {
            !node
                .ancestors()
                .take_while(|around| around.node_id() != definition.node_id())
                .any(|around| is_scope(&around))
        };
        if !ends_with_return || body.dfs().any(|node| node.kind() == "yield" && own(&node)) {
            return Some(Kind::Unknown);
        }
        let key = (definition.node_id(), String::from("return"));
        let returns: Vec<_> = body
            .dfs()
            .filter(|node| node.kind() == "return_statement" && own(node))
            .collect();
        self.settle(key, || {
            let mut kind = None;
            for returned in &returns {
                let Some(value) = returned
                    .named_children()
                    .find(|child| child.kind() != "comment")
                else {
                    return Some(Kind::Unknown);
                };
                kind = join(kind, self.value_kind(&value, returned));
            }
            kind
        })
    }

    /// The fixed point of `find` for `key`, as [`Self::name_kind`] finds it for a name.
    fn settle(&self, key: (usize, String), find: impl Fn() -> Option<Kind>) -> Option<Kind> {
        if let Some(known) = self.kinds.borrow().get(&key) {
            return *known;
        }
        if let Some(assumed) = self.assumed.borrow().get(&key) {
            self.assumed_reads.set(self.assumed_reads.get() + 1);
            return *assumed;
        }
        let mut assumed = None;
        for _ in 0..KIND_ROUNDS {
            self.assumed.borrow_mut().insert(key.clone(), assumed);
            let reads = self.assumed_reads.get();
            let found = find();
            self.assumed.borrow_mut().remove(&key);
            if self.assumed_reads.get() == reads || found == assumed {
                if self.assumed.borrow().is_empty() || self.assumed_reads.get() == reads {
                    self.kinds.borrow_mut().insert(key, found);
                }
                return found;
            }
            assumed = found;
        }
        Some(Kind::Unknown)
    }

    /// The kind of a selection: rows or columns of a `DataFrame` are a `DataFrame` or a
    /// `Series`, rows of a `Series` are a `Series`, a level of a `MultiIndex` is an `Index`, and
    /// a column of a `GroupBy` is a `GroupBy`.
    fn subscript_kind(&self, selection: &Node<'t>, statement: &Node<'t>) -> Option<Kind> {
        let Some(target) = selection.field("value") else {
            return Some(Kind::Unknown);
        };
        let indexes: Vec<_> = selection.field_children("subscript").collect();
        if target.kind() == "attribute" && attribute_is(&target, &["loc", "iloc"]) {
            let Some(frame) = target.field("object") else {
                return Some(Kind::Unknown);
            };
            return Some(
                match (self.value_kind(&frame, statement)?, indexes.as_slice()) {
                    (Kind::Frame, [_]) => {
                        if self.keeps_frame(selection, statement) {
                            Kind::Frame
                        } else {
                            Kind::Pandas
                        }
                    }
                    (Kind::Frame, [_, _]) if self.keeps_frame(selection, statement) => Kind::Frame,
                    (Kind::Series, [rows]) if self.selects_rows(rows, statement) => Kind::Series,
                    _ => Kind::Unknown,
                },
            );
        }
        if target.kind() == "attribute" && attribute_is(&target, &["levels"]) {
            let Some(index) = target.field("object") else {
                return Some(Kind::Unknown);
            };
            return Some(match self.value_kind(&index, statement)? {
                Kind::Index => Kind::Index,
                _ => Kind::Unknown,
            });
        }
        Some(
            match (self.value_kind(&target, statement)?, indexes.as_slice()) {
                (Kind::Frame, [_]) => {
                    if self.keeps_frame(selection, statement) {
                        Kind::Frame
                    } else {
                        Kind::Pandas
                    }
                }
                (Kind::Series, [rows]) if self.selects_rows(rows, statement) => Kind::Series,
                (Kind::Grouped, [_]) => Kind::Grouped,
                _ => Kind::Unknown,
            },
        )
    }

    /// The kind of an attribute: the `index` of a `DataFrame` or a `Series` and the `columns`
    /// of a `DataFrame` are an `Index`, and `T` of a `DataFrame` is a `DataFrame`.
    fn attribute_kind(&self, attribute: &Node<'t>, statement: &Node<'t>) -> Option<Kind> {
        let (Some(object), Some(name)) = (attribute.field("object"), attribute.field("attribute"))
        else {
            return Some(Kind::Unknown);
        };
        let object = self.value_kind(&object, statement)?;
        Some(match (&*name.text(), object) {
            ("index", kind) if kind.is_pandas() => Kind::Index,
            ("columns", Kind::Frame) => Kind::Index,
            ("T", Kind::Frame) => Kind::Frame,
            _ => Kind::Unknown,
        })
    }

    /// Whether the name at `usage` holds a `DataFrame` that its own function or module made, and
    /// that nothing else can reach before the statement around the use runs.
    fn is_owned(&self, usage: &Node<'t>, statement: &Node<'t>) -> bool {
        if usage.kind() != "identifier" {
            return false;
        }
        let name = usage.text();
        let Some(origin) = self.binders.origin_before(statement, &name) else {
            return false;
        };
        let Binding::Assigned(Some(value)) = origin.binding else {
            return false;
        };
        let Some(binder) = names::statement_around(value.clone()) else {
            return false;
        };
        let made_here = origin.annotation.is_none()
            && match &*value.kind() {
                "subscript" => true,
                "call" => value.field("function").is_some_and(|function| {
                    function.kind() == "attribute" && !attribute_is(&function, &LEAKING_ATTRIBUTES)
                }),
                _ => false,
            };
        if !made_here || self.kind_at(&value, &binder) != Some(Kind::Frame) {
            return false;
        }
        let scope = statement
            .ancestors()
            .find(|around| around.kind() == "function_definition")
            .and_then(|function| function.field("body"))
            .or_else(|| statement.ancestors().last());
        let Some(scope) = scope else {
            return false;
        };
        let loop_around = statement
            .ancestors()
            .take_while(|around| around.node_id() != scope.node_id())
            .filter(|around| matches!(&*around.kind(), "for_statement" | "while_statement"))
            .filter(|around| !contains(around, &binder))
            .last();
        let in_window = |node: &Node<'t>| {
            let start = node.range().start;
            (start >= binder.range().end && start < statement.range().start)
                || loop_around
                    .as_ref()
                    .is_some_and(|around| contains(around, node))
        };
        scope
            .dfs()
            .filter(|node| node.kind() == "identifier" && node.text() == name)
            .all(|occurrence| {
                let nested = occurrence
                    .ancestors()
                    .take_while(|around| around.node_id() != scope.node_id())
                    .any(|around| is_scope(&around) || is_comprehension(&around));
                let declared = occurrence.parent().is_some_and(|parent| {
                    matches!(&*parent.kind(), "global_statement" | "nonlocal_statement")
                });
                !nested && !declared && (!in_window(&occurrence) || reads_only(&occurrence))
            })
    }
}

/// The value of `statement` when it is the plain assignment `name = value`, as the assignment
/// node.
fn plain_assignment<'t>(statement: &Node<'t>, name: &str) -> Option<Node<'t>> {
    let assignment = statement
        .child(0)
        .filter(|_| statement.kind() == "expression_statement")?;
    let left = assignment
        .field("left")
        .filter(|_| assignment.kind() == "assignment")?;
    (left.kind() == "identifier" && left.text() == name).then_some(assignment)
}

/// Whether `statement`, or anything inside it, binds `name`.
fn binds(statement: &Node<'_>, name: &str) -> bool {
    statement.text().contains(name)
        && statement.dfs().any(|node| {
            node.kind() == "identifier" && node.text() == name && names::is_bound(&node)
        })
}

/// Whether `node` starts a scope of its own: a function, a lambda or a class.
fn is_scope(node: &Node<'_>) -> bool {
    matches!(
        &*node.kind(),
        "function_definition" | "lambda" | "class_definition"
    )
}

/// Whether `node` is a comprehension or a generator expression.
fn is_comprehension(node: &Node<'_>) -> bool {
    matches!(
        &*node.kind(),
        "list_comprehension"
            | "set_comprehension"
            | "dictionary_comprehension"
            | "generator_expression"
    )
}

/// Whether `outer` holds `inner`.
fn contains(outer: &Node<'_>, inner: &Node<'_>) -> bool {
    let (outer, inner) = (outer.range(), inner.range());
    outer.start <= inner.start && inner.end <= outer.end
}

/// Whether the use `occurrence` of a frame's name only reads the frame and keeps no reference
/// to it or to a lazy object that holds it.
fn reads_only(occurrence: &Node<'_>) -> bool {
    let Some(parent) = occurrence.parent() else {
        return false;
    };
    match &*parent.kind() {
        "attribute" => {
            let Some(attribute) = parent.field("attribute") else {
                return false;
            };
            let attribute = attribute.text();
            let chained = parent.parent();
            let called = chained.as_ref().is_some_and(|around| {
                around.kind() == "call"
                    && around
                        .field("function")
                        .is_some_and(|function| function.node_id() == parent.node_id())
            });
            let indexed = chained.as_ref().is_some_and(|around| {
                around.kind() == "subscript"
                    && around
                        .field("value")
                        .is_some_and(|value| value.node_id() == parent.node_id())
            });
            let continued = chained.as_ref().is_some_and(|around| {
                around.kind() == "attribute"
                    && around
                        .field("object")
                        .is_some_and(|object| object.node_id() == parent.node_id())
            });
            if LEAKING_ATTRIBUTES.contains(&&*attribute) {
                false
            } else if INDEXERS.contains(&&*attribute) {
                indexed
            } else if LAZY_ATTRIBUTES.contains(&&*attribute) {
                materialized(&parent)
            } else {
                called || indexed || continued || DATA_ATTRIBUTES.contains(&&*attribute)
            }
        }
        "subscript" => parent
            .field("value")
            .is_some_and(|value| value.node_id() == occurrence.node_id()),
        "argument_list" => parent
            .parent()
            .and_then(|call| call.field("function"))
            .is_some_and(|function| {
                function.kind() == "identifier" && READING_BUILTINS.contains(&&*function.text())
            }),
        "expression_statement" | "binary_operator" | "comparison_operator" => true,
        _ => false,
    }
}

/// Whether the chain of calls, attributes and selections that starts at `start` ends in a call
/// of a method that makes a new object, such as `df.groupby("k")["v"].sum()`, and not in a lazy
/// object that keeps a reference to the frame.
fn materialized(start: &Node<'_>) -> bool {
    let mut node = start.clone();
    while let Some(parent) = node.parent() {
        let field = match &*parent.kind() {
            "call" => "function",
            "attribute" => "object",
            "subscript" => "value",
            _ => break,
        };
        if parent
            .field(field)
            .is_none_or(|held| held.node_id() != node.node_id())
        {
            break;
        }
        node = parent;
    }
    node.kind() == "call"
        && node.field("function").is_some_and(|function| {
            function.kind() == "attribute"
                && !attribute_is(&function, &LAZY_ATTRIBUTES)
                && !attribute_is(&function, &LEAKING_ATTRIBUTES)
                && !attribute_is(&function, &INDEXERS)
        })
}

impl<'t> Frames<'t> {
    /// The first statement at the top of the module `root` that assigns or writes a frame, when
    /// the module has at least `least` such statements and no function that takes a frame. Such
    /// a module is a script that builds its frames line by line.
    pub(crate) fn script_start(&self, root: &'t Root, least: usize) -> Option<usize> {
        let module = root.root();
        let mut steps = module
            .children()
            .filter(|statement| self.is_frame_statement(statement));
        let first = steps.next()?;
        (steps.count() + 1 >= least && !self.has_frame_function(&module)).then(|| first.node_id())
    }

    /// Whether `name` holds a frame where `statement` starts. A value reaches the name through
    /// its nearest earlier assignment, and from there through the names that the assigned value
    /// is built from.
    fn is_frame(&self, statement: &Node<'t>, name: &str) -> bool {
        let asked = (statement.node_id(), name.to_owned());
        if let Some(known) = self.known.borrow().get(&asked) {
            return *known;
        }
        let mut proven = false;
        let mut followed = HashSet::new();
        let mut open = vec![(statement.clone(), name.to_owned())];
        while let Some((statement, name)) = open.pop() {
            let key = (statement.node_id(), name);
            let known = self.known.borrow().get(&key).copied();
            if known == Some(true) {
                proven = true;
                break;
            }
            if known == Some(false) || !followed.insert(key.clone()) {
                continue;
            }
            let Some(origin) = self.binders.origin_before(&statement, &key.1) else {
                continue;
            };
            if origin
                .annotation
                .is_some_and(|hint| self.is_frame_type(&hint))
            {
                proven = true;
                break;
            }
            let Binding::Assigned(Some(value)) = origin.binding else {
                continue;
            };
            let Some(binder) = names::statement_around(value.clone()) else {
                continue;
            };
            match self.value_of(&value, &binder) {
                Value::Frame => {
                    proven = true;
                    break;
                }
                Value::FrameIf(names) => {
                    open.extend(names.into_iter().map(|name| (binder.clone(), name)));
                }
                Value::Unknown => {}
            }
        }
        self.known.borrow_mut().insert(asked, proven);
        proven
    }

    /// Whether `value`, which `statement` holds, is a frame.
    fn evaluates_to_frame(&self, value: &Node<'t>, statement: &Node<'t>) -> bool {
        match self.value_of(value, statement) {
            Value::Frame => true,
            Value::FrameIf(names) => names.iter().any(|name| self.is_frame(statement, name)),
            Value::Unknown => false,
        }
    }

    /// Whether `statement` gives a name a frame, as `df = df.dropna()` does, or writes into a
    /// frame, as `df["x"] = 1` and `df.loc[rows, "x"] = 1` do.
    fn is_frame_statement(&self, statement: &Node<'t>) -> bool {
        let Some(assignment) = statement
            .child(0)
            .filter(|_| statement.kind() == "expression_statement")
        else {
            return false;
        };
        let plain = assignment.kind() == "assignment";
        if !plain && assignment.kind() != "augmented_assignment" {
            return false;
        }
        let (Some(left), Some(right)) = (assignment.field("left"), assignment.field("right"))
        else {
            return false;
        };
        match &*left.kind() {
            "identifier" if plain => {
                (assignment.field("type")).is_some_and(|hint| self.is_frame_type(&hint))
                    || self.evaluates_to_frame(&right, statement)
            }
            "subscript" => written_frame(&left).is_some_and(|name| self.is_frame(statement, &name)),
            _ => false,
        }
    }

    /// Whether a function of `module` takes a frame: a parameter is annotated as a frame, a
    /// call passes the function a frame, or a `.pipe(...)` call passes a frame through it.
    fn has_frame_function(&self, module: &Node<'t>) -> bool {
        let functions: Vec<_> = module
            .dfs()
            .filter(|node| node.kind() == "function_definition")
            .collect();
        let annotated = |function: &Node<'t>| {
            function.field("parameters").is_some_and(|parameters| {
                parameters
                    .children()
                    .filter_map(|parameter| parameter.field("type"))
                    .any(|hint| self.is_frame_type(&hint))
            })
        };
        if functions.iter().any(annotated) {
            return true;
        }
        let defined: HashSet<String> = functions
            .iter()
            .filter_map(|function| function.field("name"))
            .map(|name| name.text().into_owned())
            .collect();
        if defined.is_empty() {
            return false;
        }
        module
            .dfs()
            .filter(|node| node.kind() == "call")
            .any(|call| {
                let Some(function) = call.field("function") else {
                    return false;
                };
                let mut passed = arguments(&call).into_iter();
                match &*function.kind() {
                    "identifier" if defined.contains(&*function.text()) => {
                        names::statement_around(call.clone()).is_some_and(|statement| {
                            passed.any(|value| self.evaluates_to_frame(&value, &statement))
                        })
                    }
                    "attribute" if attribute_is(&function, &["pipe"]) => passed.any(|value| {
                        value.kind() == "identifier" && defined.contains(&*value.text())
                    }),
                    _ => false,
                }
            })
    }

    /// What the code of `value`, which `statement` holds, proves about it.
    fn value_of(&self, value: &Node<'t>, statement: &Node<'t>) -> Value {
        match &*value.kind() {
            "parenthesized_expression" => {
                inner(value).map_or(Value::Unknown, |inner| self.value_of(&inner, statement))
            }
            "identifier" => Value::FrameIf(vec![value.text().into_owned()]),
            "call" => self.call_value(value, statement),
            "subscript" => self.selection_value(value, statement),
            _ => Value::Unknown,
        }
    }

    /// What a call proves: a call of pandas that makes a frame, or a method of a frame that
    /// returns one.
    fn call_value(&self, call: &Node<'t>, statement: &Node<'t>) -> Value {
        let Some(function) = call.field("function") else {
            return Value::Unknown;
        };
        if let Some(name) = self.pandas_function(&function) {
            return self.made_value(&name, call, statement);
        }
        let returns_frame = function.kind() == "attribute"
            && attribute_is(&function, &FRAME_METHODS)
            && !passes(call, &["inplace"]);
        match function.field("object").filter(|_| returns_frame) {
            Some(receiver) => self.value_of(&receiver, statement),
            None => Value::Unknown,
        }
    }

    /// The name of the function of pandas that `function` is, as in `read_csv` for
    /// `pd.read_csv` and `DataFrame.from_dict` for `pd.DataFrame.from_dict`. `None` when the
    /// name does not start at an import of pandas, and for a function of pandas that makes no
    /// frame.
    fn pandas_function(&self, function: &Node<'t>) -> Option<String> {
        let start = dotted_start(function)?;
        let text = function.text();
        let name = match text.split_once('.') {
            Some((_, name)) => name,
            None => &*text,
        };
        let makes_frame = READERS.contains(&name) || MAKERS.contains(&name) || name == CONCAT;
        (makes_frame && self.pandas.binds(&start)).then(|| name.to_owned())
    }

    /// What a call of the pandas function `name` proves.
    fn made_value(&self, name: &str, call: &Node<'t>, statement: &Node<'t>) -> Value {
        if READERS.contains(&name) {
            return if passes(call, &NOT_ONE_FRAME) {
                Value::Unknown
            } else {
                Value::Frame
            };
        }
        if MAKERS.contains(&name) {
            return Value::Frame;
        }
        let axis = syntax::keyword_arg(call, "axis").map(|axis| axis.text().into_owned());
        if matches!(axis.as_deref(), Some("1" | "\"columns\"" | "'columns'")) {
            return Value::Frame;
        }
        let parts = syntax::keyword_arg(call, "objs").or_else(|| {
            (call.field("arguments")?.named_children())
                .find(|argument| !matches!(&*argument.kind(), "comment" | "keyword_argument"))
        });
        let Some(parts) = parts.filter(|parts| parts.kind() == "list") else {
            return Value::Unknown;
        };
        let mut names = Vec::new();
        for part in parts.named_children() {
            match self.value_of(&part, statement) {
                Value::Frame => return Value::Frame,
                Value::FrameIf(found) => names.extend(found),
                Value::Unknown => {}
            }
        }
        if names.is_empty() {
            Value::Unknown
        } else {
            Value::FrameIf(names)
        }
    }

    /// What a selection proves: rows or a list of columns of a frame are a frame, and one
    /// column or one row is not.
    fn selection_value(&self, selection: &Node<'t>, statement: &Node<'t>) -> Value {
        let Some(target) = selection.field("value") else {
            return Value::Unknown;
        };
        let by_position = target.kind() == "attribute" && attribute_is(&target, &["loc", "iloc"]);
        let frame = if by_position {
            target.field("object")
        } else {
            Some(target)
        };
        frame
            .filter(|_| self.keeps_frame(selection, statement))
            .map_or(Value::Unknown, |frame| self.value_of(&frame, statement))
    }

    /// Whether the selection `selection` of a frame keeps whole rows, and a list or slice of
    /// columns when it is a `.loc` or `.iloc` selection, so that it is a frame too.
    fn keeps_frame(&self, selection: &Node<'t>, statement: &Node<'t>) -> bool {
        let Some(target) = selection.field("value") else {
            return false;
        };
        let indexes: Vec<_> = selection.field_children("subscript").collect();
        let whole_rows =
            |index: &Node<'t>| index.kind() == "list" || self.selects_rows(index, statement);
        let by_position = target.kind() == "attribute" && attribute_is(&target, &["loc", "iloc"]);
        match indexes.as_slice() {
            [rows] => whole_rows(rows),
            [rows, columns] if by_position => {
                whole_rows(rows) && matches!(&*columns.kind(), "list" | "slice")
            }
            _ => false,
        }
    }

    /// Whether `index`, which `statement` holds, selects rows by a condition or a slice, and
    /// not one column or one row by its label.
    fn selects_rows(&self, index: &Node<'t>, statement: &Node<'t>) -> bool {
        let operator = || index.field("operator").map(|operator| operator.text());
        match &*index.kind() {
            "slice" | "lambda" | "comparison_operator" => true,
            "parenthesized_expression" => {
                inner(index).is_some_and(|inner| self.selects_rows(&inner, statement))
            }
            "binary_operator" => operator().is_some_and(|sign| matches!(&*sign, "&" | "|" | "^")),
            "unary_operator" => operator().is_some_and(|sign| sign == "~"),
            "call" => (index.field("function"))
                .is_some_and(|function| attribute_is(&function, &MASK_METHODS)),
            "identifier" => {
                (self.binders.origin_before(statement, &index.text())).is_some_and(|origin| {
                    let Binding::Assigned(Some(value)) = origin.binding else {
                        return false;
                    };
                    value.kind() != "identifier"
                        && names::statement_around(value.clone())
                            .is_some_and(|binder| self.selects_rows(&value, &binder))
                })
            }
            _ => false,
        }
    }

    /// Whether `hint` is the annotation of a frame, as in `df: pd.DataFrame`.
    fn is_frame_type(&self, hint: &Node<'t>) -> bool {
        let Some(named) = hint
            .named_children()
            .next()
            .filter(|_| hint.kind() == "type")
        else {
            return false;
        };
        let text = named.text();
        (text == "DataFrame" || text.ends_with(".DataFrame"))
            && dotted_start(&named).is_some_and(|start| self.pandas.binds(&start))
    }
}

/// The first name of `dotted`, as `pd` in `pd.DataFrame.from_dict`. `None` when `dotted` is not
/// only names joined by dots, so that `pd.read_csv(path).dropna` is no function of pandas.
fn dotted_start<'t>(dotted: &Node<'t>) -> Option<Node<'t>> {
    let mut start = dotted.clone();
    while start.kind() == "attribute" {
        start = start.field("object")?;
    }
    (start.kind() == "identifier").then_some(start)
}

/// The name of the frame that an assignment to `target` writes into: `df` in `df["x"]` and in
/// `df.loc[rows, "x"]`.
fn written_frame(target: &Node<'_>) -> Option<String> {
    let written = target.field("value")?;
    let name = match &*written.kind() {
        "identifier" => written,
        "attribute" if attribute_is(&written, &["loc", "iloc", "at", "iat"]) => written
            .field("object")
            .filter(|object| object.kind() == "identifier")?,
        _ => return None,
    };
    Some(name.text().into_owned())
}

/// The expression inside a pair of parentheses.
fn inner<'t>(parenthesized: &Node<'t>) -> Option<Node<'t>> {
    parenthesized
        .named_children()
        .find(|child| child.kind() != "comment")
}

/// Whether `node` is `something.<name>` for one of `names`.
fn attribute_is(node: &Node<'_>, names: &[&str]) -> bool {
    node.kind() == "attribute"
        && node
            .field("attribute")
            .is_some_and(|attribute| names.contains(&&*attribute.text()))
}

/// The values that `call` passes, by position and by keyword.
fn arguments<'t>(call: &Node<'t>) -> Vec<Node<'t>> {
    let Some(list) = call
        .field("arguments")
        .filter(|list| list.kind() == "argument_list")
    else {
        return Vec::new();
    };
    list.named_children()
        .filter_map(|argument| match &*argument.kind() {
            "comment" => None,
            "keyword_argument" => argument.field("value"),
            _ => Some(argument),
        })
        .collect()
}

/// Whether `call` passes one of the keywords `names`, or `**options`, which can hold any of
/// them.
fn passes(call: &Node<'_>, names: &[&str]) -> bool {
    names
        .iter()
        .any(|name| syntax::keyword_arg(call, name).is_some())
        || call.field("arguments").is_some_and(|list| {
            list.named_children()
                .any(|argument| argument.kind() == "dictionary_splat")
        })
}
