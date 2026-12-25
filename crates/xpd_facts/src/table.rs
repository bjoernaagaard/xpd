//! What the operations of pandas and Polars make from a table.

use ruff_python_ast::name::Name;
use ruff_python_ast::{self as ast, Expr};
use ruff_text_size::Ranged;
use xpd_models::{Library, Member, Returns, Shape, sets};
use xpd_python::Source;

use crate::code;
use crate::eval::{Callee, Eval};
use crate::lattice::{Columns, DomainFact, Grouping, Key, Names, Strength, TableFact};

/// A join call with a key that the code spells out.
struct Join<'a> {
    left: &'a Expr,
    right: &'a Expr,
    key: Names,
    /// The `validate=` of the call, when it names a cardinality.
    validation: Option<(bool, bool)>,
    /// Whether the call has a `validate=` that is not a known cardinality, such as a variable.
    unread_validation: bool,
    how: Option<Name>,
    is_merge: bool,
}

/// Which sides `validate=` checks: the left one and the right one.
fn checked_sides(validation: &str) -> Option<(bool, bool)> {
    match validation {
        "1:1" | "one_to_one" => Some((true, true)),
        "1:m" | "one_to_many" => Some((true, false)),
        "m:1" | "many_to_one" => Some((false, true)),
        "m:m" | "many_to_many" => Some((false, false)),
        _ => None,
    }
}

fn is_aggregator(method: &str) -> bool {
    sets::pandas::GROUP_AGGREGATORS.contains(&method)
        || sets::polars::GROUP_AGGREGATORS.contains(&method)
}

fn is_mask_method(method: &str) -> bool {
    sets::pandas::MASKS.contains(&method) || sets::polars::MASKS.contains(&method)
}

/// The shapes that a value of `shape` may have.
fn shapes(shape: Shape) -> &'static [Shape] {
    match shape {
        Shape::FrameOrSeries => &[Shape::Frame, Shape::Series],
        Shape::Frame => &[Shape::Frame],
        Shape::Series => &[Shape::Series],
        Shape::Index => &[Shape::Index],
        Shape::Grouped => &[Shape::Grouped],
        Shape::Lazy => &[Shape::Lazy],
        Shape::Array | Shape::Estimator | Shape::Figure => &[],
    }
}

impl DomainFact {
    /// The fact after a write into the object: into `column`, or anywhere in it.
    #[must_use]
    pub(crate) fn after_write(self, column: Option<Name>) -> Self {
        match self {
            Self::Table(table) => {
                let table = (*table).clone();
                TableFact {
                    columns: match column {
                        Some(column) => table.columns.with(column),
                        None => Columns::Unknown,
                    },
                    keys: Vec::new(),
                    ..table
                }
                .into()
            }
            fact => fact.after_unseen_code(),
        }
    }

    /// The fact after the object was passed to code that may change it. A Polars table does not
    /// change in place.
    #[must_use]
    pub(crate) fn after_pass(self) -> Self {
        match self {
            Self::Table(table) => {
                let table = (*table).clone();
                TableFact {
                    columns: match table.library {
                        Some(Library::Polars) => table.columns,
                        _ => Columns::Unknown,
                    },
                    keys: (table.keys.into_iter())
                        .filter(|key| key.library == Library::Polars)
                        .collect(),
                    ..table
                }
                .into()
            }
            fact => fact,
        }
    }
}

impl TableFact {
    /// This fact with `keys`, for a table that has the same rows or fewer.
    fn with_keys(mut self, keys: Vec<Key>) -> Self {
        self.keys = keys;
        self
    }
}

fn bare(library: Library, shape: Shape) -> TableFact {
    TableFact::new(library, shape)
}

impl Eval<'_> {
    /// `fact` for the constructor call `call`, with the columns of a dictionary literal.
    pub(crate) fn constructed(fact: DomainFact, call: &ast::ExprCall) -> DomainFact {
        let DomainFact::Table(table) = &fact else {
            return fact;
        };
        let data = code::keyword(call, "data").or_else(|| code::positional(call, 0));
        let Some(Expr::Dict(data)) = data.filter(|_| table.shape == Some(Shape::Frame)) else {
            return fact;
        };
        let columns: Option<Names> = (data.items.iter())
            .map(|item| item.key.as_ref().and_then(code::string))
            .collect();
        TableFact {
            columns: columns.map_or(Columns::Unknown, Columns::Exact),
            ..(**table).clone()
        }
        .into()
    }

    /// The columns that `expr` spells out, or that a name which nothing has changed since holds.
    fn names(&self, expr: &Expr) -> Option<Names> {
        let Expr::Name(name) = expr else {
            return code::column_names(expr);
        };
        let reaching = self.sem.before(name);
        let [definition] = reaching.definitions.as_slice() else {
            return None;
        };
        let Source::Assigned { value, .. } = self.source(*definition) else {
            return None;
        };
        if reaching.may_be_unbound || reaching.outside_function {
            return None;
        }
        let levels = self.levels(name.start());
        let since = self.bound_at(*definition);
        let writes = self.written(&name.id, since, name.start(), &levels);
        code::column_names(value).filter(|_| !writes)
    }

    /// The column names that a call gives by `keyword` or by its first argument.
    fn named_columns(&self, call: &ast::ExprCall, keyword: &str) -> Option<Names> {
        if code::passes_splat(call) {
            return None;
        }
        match code::keyword(call, keyword) {
            Some(value) => self.names(value),
            None => self.names(code::positional(call, 0)?),
        }
    }

    /// The column names that a call gives by position, when it passes nothing else.
    fn listed_columns(&self, call: &ast::ExprCall) -> Option<Names> {
        if code::passes_splat(call) || !call.arguments.keywords.is_empty() {
            return None;
        }
        let mut all = Names::new();
        for argument in &call.arguments.args {
            all.extend(self.names(argument)?);
        }
        (!all.is_empty()).then_some(all)
    }

    /// What the method `method` of a table, or of a value that may be one, gives.
    pub(crate) fn table_method(
        &self,
        receiver: &DomainFact,
        method: &str,
        call: &ast::ExprCall,
    ) -> DomainFact {
        let unproven = TableFact::unproven();
        let table = receiver.table().unwrap_or(&unproven);
        let typed = Self::typed_method(table, method, call);
        let mut made = typed.table().cloned().unwrap_or_else(TableFact::unproven);
        if code::passes_inplace(call) {
            return typed;
        }
        made.columns = self.columns_after(table, method, call);
        made.keys = self.keys_after(table, method, call);
        made.grouping = self.grouping(table, method, call);
        if let Some(grouping) = &table.grouping
            && is_aggregator(method)
        {
            made.keys = Vec::new();
            if grouping.as_columns {
                made.keys.push(established(&grouping.key, grouping.library));
            } else {
                made.index_key = Some(grouping.key.clone());
            }
        }
        self.joined(made.into(), call)
    }

    /// The shape that a method gives a receiver of a known shape.
    fn typed_method(table: &TableFact, method: &str, call: &ast::ExprCall) -> DomainFact {
        let (Some(library), Some(shape)) = (table.library, table.shape) else {
            return DomainFact::Unknown;
        };
        let mut joined = DomainFact::Bottom;
        for on in shapes(shape) {
            let Some(member) = xpd_models::method(library, *on, method) else {
                continue;
            };
            joined = joined.join(Self::member_result(member, *on, call));
        }
        match joined {
            DomainFact::Bottom => DomainFact::Unknown,
            fact => fact,
        }
    }

    fn member_result(member: &Member, on: Shape, call: &ast::ExprCall) -> DomainFact {
        if code::passes(call, member.unless) {
            return DomainFact::Unknown;
        }
        let shape = match member.returns {
            Returns::Shape(shape) => shape,
            Returns::Receiver => on,
            Returns::Reset => match code::keyword(call, "drop") {
                Some(drop) if code::is_true(drop) => on,
                _ => Shape::Frame,
            },
            Returns::Concat | Returns::Levels => return DomainFact::Unknown,
        };
        bare(member.library, shape).into()
    }

    /// `pandas.concat`: a frame when it joins columns or when a part is one.
    pub(crate) fn concat(&self, call: &ast::ExprCall) -> DomainFact {
        let made = |shape| bare(Library::Pandas, shape).into();
        let by_column = code::keyword(call, "axis").is_some_and(|axis| {
            code::integer(axis) == Some(1)
                || code::string(axis).is_some_and(|name| name == "columns")
        });
        if by_column {
            return made(Shape::Frame);
        }
        let parts = code::keyword(call, "objs").or_else(|| code::positional(call, 0));
        let parts = match parts {
            Some(Expr::List(list)) => &list.elts,
            Some(Expr::Tuple(tuple)) => &tuple.elts,
            _ => return made(Shape::FrameOrSeries),
        };
        let facts: Vec<_> = parts.iter().map(|part| self.fact(part)).collect();
        if facts.contains(&DomainFact::Bottom) {
            return DomainFact::Bottom;
        }
        let is =
            |fact: &DomainFact, shape| fact.table().is_some_and(|table| table.is_pandas(shape));
        if facts.iter().any(|fact| is(fact, Shape::Frame)) {
            made(Shape::Frame)
        } else if !facts.is_empty() && facts.iter().all(|fact| is(fact, Shape::Series)) {
            made(Shape::Series)
        } else {
            made(Shape::FrameOrSeries)
        }
    }

    pub(crate) fn table_attribute(table: &TableFact, name: &str) -> DomainFact {
        let (Some(library), Some(shape)) = (table.library, table.shape) else {
            return DomainFact::Unknown;
        };
        let mut joined = DomainFact::Bottom;
        for on in shapes(shape) {
            let returns = xpd_models::attribute(library, *on, name).map(|member| member.returns);
            joined = joined.join(match returns {
                Some(Returns::Shape(shape)) => bare(library, shape).into(),
                _ => DomainFact::Unknown,
            });
        }
        joined
    }

    /// What a subscript of a table gives. `None` when the value is not known to be one.
    pub(crate) fn selection(&self, subscript: &ast::ExprSubscript) -> Option<DomainFact> {
        let indexes = match &*subscript.slice {
            Expr::Tuple(tuple) if !tuple.parenthesized => tuple.elts.as_slice(),
            index => std::slice::from_ref(index),
        };
        let (object, by_position) = match &*subscript.value {
            Expr::Attribute(attribute) if matches!(attribute.attr.as_str(), "loc" | "iloc") => {
                (&*attribute.value, true)
            }
            Expr::Attribute(attribute) if attribute.attr.as_str() == "levels" => {
                let fact = self.fact(&attribute.value);
                let table = fact.table()?;
                return Some(if table.is_pandas(Shape::Index) {
                    bare(Library::Pandas, Shape::Index).into()
                } else {
                    DomainFact::Unknown
                });
            }
            value => (value, false),
        };
        let fact = match self.fact(object) {
            DomainFact::Bottom => return Some(DomainFact::Bottom),
            DomainFact::Table(table) => table,
            _ => return None,
        };
        let keys = Self::selected_keys(&fact, indexes);
        let mut made = match fact.library.zip(fact.shape) {
            Some((Library::Pandas, shape)) => self
                .pandas_selection(shape, indexes, by_position)
                .map_or_else(TableFact::unproven, |shape| bare(Library::Pandas, shape)),
            _ => TableFact::unproven(),
        };
        if made.shape == Some(Shape::Frame) {
            made.columns = match indexes {
                [Expr::List(_)] => {
                    code::column_names(&indexes[0]).map_or(Columns::Unknown, Columns::Exact)
                }
                [_] => fact.columns.clone(),
                _ => Columns::Unknown,
            };
        }
        if !by_position && indexes.len() == 1 {
            made.grouping.clone_from(&fact.grouping);
        }
        Some(made.with_keys(keys).into())
    }

    fn pandas_selection(&self, shape: Shape, indexes: &[Expr], by_position: bool) -> Option<Shape> {
        match (shape, indexes) {
            (Shape::Frame, [_]) => Some(if self.keeps_frame(indexes, by_position) {
                Shape::Frame
            } else {
                Shape::FrameOrSeries
            }),
            (Shape::Frame, [_, _]) if by_position && self.keeps_frame(indexes, true) => {
                Some(Shape::Frame)
            }
            (Shape::Series, [rows]) if self.selects_rows(rows) => Some(Shape::Series),
            (Shape::Grouped, [_]) if !by_position => Some(Shape::Grouped),
            _ => None,
        }
    }

    /// Whether a selection from a frame keeps whole rows, and a list or slice of columns, so that
    /// it is a frame too.
    fn keeps_frame(&self, indexes: &[Expr], by_position: bool) -> bool {
        let whole_rows = |index: &Expr| index.is_list_expr() || self.selects_rows(index);
        match indexes {
            [rows] => whole_rows(rows),
            [rows, columns] if by_position => {
                whole_rows(rows) && matches!(columns, Expr::List(_) | Expr::Slice(_))
            }
            _ => false,
        }
    }

    /// Whether `index` selects rows by a condition or a slice, and not by one label.
    fn selects_rows(&self, index: &Expr) -> bool {
        match index {
            Expr::Slice(_) | Expr::Lambda(_) | Expr::Compare(_) => true,
            Expr::BinOp(operation) => matches!(
                operation.op,
                ast::Operator::BitAnd | ast::Operator::BitOr | ast::Operator::BitXor
            ),
            Expr::UnaryOp(operation) => operation.op == ast::UnaryOp::Invert,
            Expr::Call(_) => {
                code::method_call(index).is_some_and(|(_, method, _)| is_mask_method(method))
            }
            Expr::Name(name) => {
                let reaching = self.sem.before(name);
                !reaching.may_be_unbound
                    && !reaching.outside_function
                    && !reaching.definitions.is_empty()
                    && reaching.definitions.iter().all(|definition| {
                        matches!(
                            self.source(*definition),
                            Source::Assigned { value, .. }
                                if !value.is_name_expr() && self.selects_rows(value)
                        )
                    })
            }
            _ => false,
        }
    }

    /// The keys that a selection keeps: all of them for a filter of rows, and those whose columns
    /// it picks for a list of columns.
    fn selected_keys(table: &TableFact, indexes: &[Expr]) -> Vec<Key> {
        let [index] = indexes else {
            return Vec::new();
        };
        if is_row_mask(index) {
            return table.keys.clone();
        }
        let picked = code::column_names(index).filter(|_| index.is_list_expr());
        let Some(picked) = picked else {
            return Vec::new();
        };
        (table.keys.iter())
            .filter(|key| key.columns.is_subset(&picked))
            .cloned()
            .collect()
    }

    /// The grouping that `groupby` or `group_by` makes.
    fn grouping(&self, table: &TableFact, method: &str, call: &ast::ExprCall) -> Option<Grouping> {
        let library = match method {
            "groupby" => Library::Pandas,
            "group_by" => Library::Polars,
            _ => return None,
        };
        if table.library.is_some_and(|own| own != library) || code::passes_splat(call) {
            return None;
        }
        if library == Library::Polars {
            return Some(Grouping {
                key: self.listed_columns(call)?,
                library,
                as_columns: true,
            });
        }
        if ["level", "axis"]
            .iter()
            .any(|name| code::keyword(call, name).is_some())
        {
            return None;
        }
        Some(Grouping {
            key: self.named_columns(call, "by")?,
            library,
            as_columns: code::keyword(call, "as_index").is_some_and(code::is_false),
        })
    }

    /// The columns of what a method that keeps the rows of a table makes.
    fn columns_after(&self, table: &TableFact, method: &str, call: &ast::ExprCall) -> Columns {
        let columns = table.columns.clone();
        match method {
            "assign" | "with_columns" => match written_keywords(call) {
                Some(written) => written.into_iter().fold(columns, Columns::with),
                None => Columns::Unknown,
            },
            "drop" => (self.named_columns(call, "columns"))
                .filter(|_| {
                    table.library == Some(Library::Polars)
                        || code::keyword(call, "columns").is_some()
                })
                .map_or(Columns::Unknown, |dropped| columns.without(&dropped)),
            "select" => (self.listed_columns(call)).map_or(Columns::Unknown, Columns::Exact),
            "drop_duplicates" | "unique" => columns,
            method if is_row_preserver(method) => columns,
            _ => Columns::Unknown,
        }
    }

    /// The keys of what a method makes from a table with the keys of `table`.
    fn keys_after(&self, table: &TableFact, method: &str, call: &ast::ExprCall) -> Vec<Key> {
        let keep = |keeps: &dyn Fn(&Key) -> bool| -> Vec<Key> {
            table
                .keys
                .iter()
                .filter(|key| keeps(key))
                .cloned()
                .collect()
        };
        match method {
            "drop_duplicates" | "unique" => {
                let library = if method == "unique" {
                    Library::Polars
                } else {
                    Library::Pandas
                };
                let mut keys = table.keys.clone();
                keys.extend(
                    (self.named_columns(call, "subset")).map(|key| established(&key, library)),
                );
                keys
            }
            "reset_index" => match &table.index_key {
                Some(key) if code::keyword(call, "drop").is_none() => {
                    vec![established(key, Library::Pandas)]
                }
                _ => table.keys.clone(),
            },
            "filter" => keep(&|key| key.library == Library::Polars),
            "assign" | "with_columns" => written_keywords(call).map_or_else(Vec::new, |written| {
                keep(&|key| key.columns.is_disjoint(&written))
            }),
            "rename" => renamed(call).map_or_else(Vec::new, |renamed| {
                keep(&|key| key.columns.is_disjoint(&renamed))
            }),
            "drop" => (self.named_columns(call, "columns")).map_or_else(Vec::new, |dropped| {
                keep(&|key| key.columns.is_disjoint(&dropped))
            }),
            "select" => (self.listed_columns(call)).map_or_else(Vec::new, |columns| {
                keep(&|key| key.columns.is_subset(&columns))
            }),
            method if is_row_preserver(method) => table.keys.clone(),
            _ => Vec::new(),
        }
    }

    /// `fact` with the key of the join that `call` is, when both sides are unique on it.
    pub(crate) fn joined(&self, fact: DomainFact, call: &ast::ExprCall) -> DomainFact {
        let Some(join) = self.join(call) else {
            return fact;
        };
        let keys = self.join_result(&join);
        let table = fact.table().cloned().unwrap_or_else(TableFact::unproven);
        table.with_keys(keys).into()
    }

    /// The keys of what a join makes. A semi or anti join only filters the left side.
    fn join_result(&self, join: &Join<'_>) -> Vec<Key> {
        let keys = |side: &Expr| {
            (self.fact(side).table()).map_or_else(Vec::new, |table| table.keys.clone())
        };
        let how = join.how.as_ref().map(Name::as_str);
        if matches!(how, Some("semi" | "anti" | "left_anti")) {
            return keys(join.left);
        }
        if how == Some("cross") || join.unread_validation {
            return Vec::new();
        }
        let covering = |keys: Vec<Key>| keys.into_iter().find(|key| key.covers(&join.key));
        let (left, right) = (covering(keys(join.left)), covering(keys(join.right)));
        let (left_checked, right_checked) = join.validation.unwrap_or_default();
        if !(left_checked || left.is_some()) || !(right_checked || right.is_some()) {
            return Vec::new();
        }
        let library = left.or(right).map_or(
            if join.is_merge {
                Library::Pandas
            } else {
                Library::Polars
            },
            |key| key.library,
        );
        vec![Key {
            columns: join.key.clone(),
            library,
            strength: match library {
                Library::Polars => Strength::AmongPresentKeys,
                _ => Strength::AllKeys,
            },
        }]
    }

    /// What `call` says when it is a join on a key that the code spells out.
    fn join<'a>(&self, call: &'a ast::ExprCall) -> Option<Join<'a>> {
        let function = call.func.as_attribute_expr();
        let method = match &*call.func {
            Expr::Attribute(attribute) => attribute.attr.as_str(),
            Expr::Name(name) => name.id.as_str(),
            _ => return None,
        };
        if !matches!(method, "merge" | "join") || code::passes_splat(call) {
            return None;
        }
        let key = code::keyword(call, "on")?;
        let of_library =
            matches!(self.callee(&call.func), Callee::Library(path) if path == "pandas.merge");
        let (left, next) = if of_library {
            match code::keyword(call, "left") {
                Some(left) => (left, 0),
                None => (code::positional(call, 0)?, 1),
            }
        } else {
            (&*function?.value, 0)
        };
        let right = code::keyword(call, "right")
            .or_else(|| code::keyword(call, "other"))
            .or_else(|| code::positional(call, next))?;
        let validate = code::keyword(call, "validate");
        let validation =
            (validate.and_then(code::string)).and_then(|text| checked_sides(text.as_str()));
        Some(Join {
            left,
            right,
            key: self.names(key)?,
            validation,
            unread_validation: validate.is_some() && validation.is_none(),
            how: match code::keyword(call, "how") {
                Some(how) => code::string(how).or_else(|| Some(Name::new_static("unread"))),
                None => None,
            },
            is_merge: method == "merge",
        })
    }

    /// Whether the join `call` cannot repeat a row of the side that it keeps. A left join keeps
    /// the left rows, which a unique right key leaves as they are, and a right join mirrors that.
    /// Any other join needs both keys to be unique.
    pub(crate) fn join_keeps_rows(&self, call: &ast::ExprCall) -> bool {
        let Some(join) = self.join(call).filter(|join| !join.unread_validation) else {
            return false;
        };
        let unique = |side: &Expr| {
            self.fact(side)
                .table()
                .is_some_and(|table| table.keys.iter().any(|key| key.covers(&join.key)))
        };
        match join.how.as_deref() {
            Some("left") => unique(join.right),
            Some("right") => unique(join.left),
            _ => unique(join.left) && unique(join.right),
        }
    }
}

fn established(columns: &Names, library: Library) -> Key {
    Key {
        columns: columns.clone(),
        library,
        strength: Strength::AllKeys,
    }
}

fn is_row_preserver(method: &str) -> bool {
    sets::pandas::ROW_PRESERVERS.contains(&method) || sets::polars::ROW_PRESERVERS.contains(&method)
}

/// The columns that `assign(name=...)` writes. `None` when it also passes something else.
fn written_keywords(call: &ast::ExprCall) -> Option<Names> {
    if !call.arguments.args.is_empty() {
        return None;
    }
    (call.arguments.keywords.iter())
        .map(|keyword| keyword.arg.as_ref().map(|name| name.id.clone()))
        .collect()
}

/// Every old and new name of `rename(columns={...})` or `rename({...})`.
fn renamed(call: &ast::ExprCall) -> Option<Names> {
    if code::passes_splat(call) {
        return None;
    }
    let mapping = code::keyword(call, "columns").or_else(|| code::positional(call, 0))?;
    let mut names = Names::new();
    for item in &mapping.as_dict_expr()?.items {
        names.insert(code::string(item.key.as_ref()?)?);
        names.insert(code::string(&item.value)?);
    }
    Some(names)
}

/// Whether `index` is a condition on rows by its form alone.
fn is_row_mask(index: &Expr) -> bool {
    match index {
        Expr::Compare(_) => true,
        Expr::UnaryOp(operation) => operation.op == ast::UnaryOp::Invert,
        Expr::BinOp(operation) => {
            matches!(operation.op, ast::Operator::BitAnd | ast::Operator::BitOr)
        }
        Expr::Call(_) => {
            code::method_call(index).is_some_and(|(_, method, _)| is_mask_method(method))
        }
        _ => false,
    }
}
