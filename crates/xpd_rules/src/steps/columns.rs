//! The columns that one step of a pipeline reads and adds.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use xpd_python::query::python_string_literal;
use xpd_python::{PyNode, SynField, SynKind};

use super::{Function, Step, StepKind, receiver};

/// Methods that keep the columns of the frame they are called on.
pub(super) const KEEPS_COLUMNS: &[&str] = &["astype", "clip", "fillna", "mask", "round", "where"];

/// How deep a name is followed through the names it stands for.
pub(super) const DEEPEST_NAME: usize = 16;

/// How a step adds a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    /// `frame.join(new)`, which raises when the column exists.
    Join,
    /// `frame.assign(name=...)` or `frame["name"] = ...`, which replaces a column that exists.
    Replace,
}

/// One column a step adds.
#[derive(Debug)]
pub(super) struct Write {
    pub(super) name: String,
    pub(super) line: usize,
    pub(super) span: Range<usize>,
    pub(super) way: Way,
}

/// The formula of one column a step adds.
#[derive(Debug)]
pub(super) struct Formula {
    pub(super) name: String,
    /// The formula with local names replaced, a column read written `col[name]`, and the terms
    /// of each sum sorted.
    pub(super) text: String,
}

/// What reading one step function has found so far.
#[derive(Debug, Default)]
pub(super) struct Found {
    pub(super) reads: BTreeSet<String>,
    pub(super) writes: Vec<Write>,
    pub(super) formulas: Vec<Formula>,
    /// The step reads or adds columns whose names the file computes.
    pub(super) computed: bool,
}

/// What one step does, before the steps are compared.
#[derive(Debug)]
pub(super) struct StepBody {
    pub(super) step: Step,
    pub(super) writes: Vec<Write>,
    pub(super) formulas: Vec<Formula>,
}

/// Reads one step: a function, or one `.assign(...)` link of a chain.
pub(super) struct Reader<'r, 'a> {
    /// The name of the function, or the link as it is called, as in `.assign(gross)`.
    pub(super) name: String,
    pub(super) kind: StepKind,
    /// The function of a step, or the call of a link.
    pub(super) function: &'a PyNode<'r>,
    pub(super) constants: &'a BTreeMap<String, PyNode<'r>>,
    /// The frame parameter and the local names that stand for it or for a copy of it, and the
    /// parameter of each lambda that `.assign(...)` calls with the frame.
    pub(super) frames: BTreeSet<String>,
    /// Local names with one assignment, and their values.
    pub(super) locals: BTreeMap<String, PyNode<'r>>,
}

impl<'r, 'a> Reader<'r, 'a> {
    pub(super) fn new(
        name: &'a str,
        step: &'a Function<'r>,
        constants: &'a BTreeMap<String, PyNode<'r>>,
    ) -> Option<Self> {
        let frame = (step.parameters.first())
            .cloned()
            .filter(|first| first != "self" && first != "cls")?;
        let function = &step.definition;
        let body = function.field(SynField::Body)?;
        let mut assigned: BTreeMap<String, Vec<PyNode<'r>>> = BTreeMap::new();
        for assignment in body.dfs().filter(|n| n.kind() == SynKind::Assignment) {
            if let (Some(left), Some(right)) = (
                assignment.field(SynField::Left),
                assignment.field(SynField::Right),
            ) && left.kind() == SynKind::Identifier
            {
                assigned
                    .entry(left.text().to_owned())
                    .or_default()
                    .push(right);
            }
        }
        let mut frames = BTreeSet::from([frame.clone()]);
        frames.extend(
            body.dfs()
                .filter(|n| is_method_call(*n, "assign"))
                .flat_map(|a| lambda_frames(a)),
        );
        let mut locals = BTreeMap::new();
        for (local, mut values) in assigned {
            let Some(value) = values.pop().filter(|_| values.is_empty()) else {
                continue;
            };
            let text = value.text();
            if local != frame && (text == frame || text == format!("{frame}.copy()")) {
                frames.insert(local);
            } else if local != frame {
                locals.insert(local, value);
            }
        }
        Some(Self {
            name: name.to_owned(),
            kind: StepKind::Function,
            function,
            constants,
            frames,
            locals,
        })
    }

    /// A reader for one `.assign(...)` call of a chain. Its frames are the parameters of the
    /// lambdas it passes and the name the chain starts at.
    pub(super) fn for_link(
        link: &'a PyNode<'r>,
        constants: &'a BTreeMap<String, PyNode<'r>>,
    ) -> Self {
        let mut columns: Vec<String> = keywords(*link).into_iter().map(|(name, _)| name).collect();
        if columns.len() > NAMED_COLUMNS {
            columns.truncate(NAMED_COLUMNS);
            columns.push("...".to_owned());
        }
        let mut frames: BTreeSet<String> = lambda_frames(*link).into_iter().collect();
        frames.extend(chain_start(*link));
        Self {
            name: format!(".assign({})", columns.join(", ")),
            kind: StepKind::Link,
            function: link,
            constants,
            frames,
            locals: BTreeMap::new(),
        }
    }

    fn line(node: PyNode<'_>) -> usize {
        node.line()
    }

    /// The column names an index stands for, or `None` when the file computes them.
    fn names(&self, node: PyNode<'r>, depth: usize) -> Option<Vec<String>> {
        if depth > DEEPEST_NAME {
            return None;
        }
        match node.kind() {
            SynKind::String => python_string_literal(node).map(|name| vec![name]),
            SynKind::Identifier => {
                let name = node.text();
                let value = self.locals.get(name).or_else(|| self.constants.get(name))?;
                self.names(*value, depth + 1)
            }
            SynKind::ParenthesizedExpression => {
                let inner = node.named_children().next()?;
                self.names(inner, depth + 1)
            }
            SynKind::List => {
                let mut all = Vec::new();
                for item in node.named_children() {
                    all.extend(self.names(item, depth + 1)?);
                }
                Some(all)
            }
            SynKind::BinaryOperator
                if node
                    .field(SynField::Operator)
                    .is_some_and(|o| o.text() == "+") =>
            {
                let mut all = self.names(node.field(SynField::Left)?, depth + 1)?;
                all.extend(self.names(node.field(SynField::Right)?, depth + 1)?);
                Some(all)
            }
            _ => None,
        }
    }

    /// The column an indexed frame names: `frame[...]`, or `frame.loc[..., column]`.
    fn frame_index(&self, subscript: PyNode<'r>) -> Option<PyNode<'r>> {
        let value = subscript.field(SynField::Value)?;
        let index = subscript.field(SynField::Subscript)?;
        if value.kind() == SynKind::Identifier && self.frames.contains(value.text()) {
            return Some(index);
        }
        if is_method_call(value, "groupby")
            && receiver(value).is_some_and(|object| self.frames.contains(object.text()))
        {
            return Some(index);
        }
        let through_indexer = value.kind() == SynKind::Attribute
            && value
                .field(SynField::Attribute)
                .is_some_and(|a| matches!(a.text(), "loc" | "at"))
            && value
                .field(SynField::Object)
                .is_some_and(|o| self.frames.contains(o.text()));
        if !through_indexer {
            return None;
        }
        (subscript.field_children(SynField::Subscript))
            .skip(1)
            .last()
    }

    /// Whether an index picks rows, as a mask or a slice does, and so names no column.
    fn selects_rows(&self, index: PyNode<'r>, depth: usize) -> bool {
        if depth > DEEPEST_NAME {
            return false;
        }
        match index.kind() {
            SynKind::Slice
            | SynKind::ComparisonOperator
            | SynKind::BooleanOperator
            | SynKind::NotOperator
            | SynKind::UnaryOperator => true,
            SynKind::BinaryOperator => index
                .field(SynField::Operator)
                .is_some_and(|o| matches!(o.text(), "&" | "|" | "^")),
            SynKind::Identifier => self
                .locals
                .get(index.text())
                .is_some_and(|value| self.selects_rows(*value, depth + 1)),
            SynKind::ParenthesizedExpression => index
                .named_children()
                .next()
                .is_some_and(|inner| self.selects_rows(inner, depth + 1)),
            _ => false,
        }
    }

    pub(super) fn read(self) -> StepBody {
        let line = Self::line(*self.function);
        let span = (self.function.field(SynField::Name))
            .map_or_else(|| self.function.range(), xpd_python::PyNode::range);
        let mut found = Found::default();
        if let Some(body) = self.function.field(SynField::Body) {
            let targets = self.record_subscript_assignments(body, &mut found);
            self.column_reads(body, &targets, &mut found);
            self.returned_columns(body, &mut found);
        }
        found.formulas.retain(|f| is_computation(&f.text));
        let mut names: Vec<String> = Vec::new();
        for write in &found.writes {
            if !names.contains(&write.name) {
                names.push(write.name.clone());
            }
        }
        StepBody {
            step: Step {
                name: self.name.clone(),
                kind: self.kind,
                line,
                span,
                reads: found.reads.into_iter().collect(),
                writes: names,
                computed: found.computed,
                attributes: self.attributes(),
            },
            writes: found.writes,
            formulas: found.formulas,
        }
    }

    /// Reads one `.assign(...)` call of a chain: each keyword adds a column, and its value reads
    /// columns through the parameter of its lambda, through `pd.col`, or through the name the
    /// chain starts at.
    pub(super) fn read_link(self) -> StepBody {
        let call = self.function;
        let method = call
            .field(SynField::Function)
            .and_then(|f| f.field(SynField::Attribute));
        let method = method.unwrap_or(*call);
        let line = Self::line(method);
        let mut found = Found::default();
        for (name, value) in keywords(*call) {
            let expression = lambda_body(value);
            self.column_reads(expression, &BTreeSet::new(), &mut found);
            found.formulas.push(self.formula(&name, expression));
            Self::record_write(name, value, Way::Replace, &mut found);
        }
        found.computed |= call
            .field(SynField::Arguments)
            .is_some_and(|a| a.children().any(|c| c.kind() == SynKind::DictionarySplat));
        found.formulas.retain(|f| is_computation(&f.text));
        StepBody {
            step: Step {
                name: self.name.clone(),
                kind: self.kind,
                line,
                span: method.range(),
                reads: found.reads.into_iter().collect(),
                writes: found.writes.iter().map(|w| w.name.clone()).collect(),
                computed: found.computed,
                attributes: Vec::new(),
            },
            writes: found.writes,
            formulas: found.formulas,
        }
    }

    /// Records `frame["name"] = value` and `frame.loc[rows, "name"] = value`, and returns where
    /// those targets start, so that they are not read as reads.
    fn record_subscript_assignments(&self, body: PyNode<'r>, found: &mut Found) -> BTreeSet<usize> {
        let mut targets: BTreeSet<usize> = BTreeSet::new();
        for assignment in body
            .dfs()
            .filter(|n| matches!(n.kind(), SynKind::Assignment | SynKind::AugmentedAssignment))
        {
            let Some(left) = assignment
                .field(SynField::Left)
                .filter(|l| l.kind() == SynKind::Subscript)
            else {
                continue;
            };
            let Some(index) = self.frame_index(left) else {
                continue;
            };
            targets.insert(left.range().start);
            let Some(names) = self.names(index, 0) else {
                found.computed = true;
                continue;
            };
            for name in names {
                if assignment.kind() == SynKind::AugmentedAssignment {
                    found.reads.insert(name.clone());
                    Self::record_write(name, assignment, Way::Replace, found);
                } else if let Some(value) = assignment.field(SynField::Right) {
                    found.formulas.push(self.formula(&name, value));
                    Self::record_write(name, assignment, Way::Replace, found);
                }
            }
        }
        targets
    }

    /// Records every `frame["name"]` that is no write target.
    fn column_reads(&self, body: PyNode<'r>, targets: &BTreeSet<usize>, found: &mut Found) {
        for subscript in body.dfs().filter(|n| n.kind() == SynKind::Subscript) {
            if targets.contains(&subscript.range().start) {
                continue;
            }
            let Some(index) = self.frame_index(subscript) else {
                continue;
            };
            match self.names(index, 0) {
                Some(names) => found.reads.extend(names),
                None => found.computed |= !self.selects_rows(index, 0),
            }
        }
        for call in body.dfs().filter(|node| is_col_call(*node)) {
            match col_name(call) {
                Some(name) => {
                    found.reads.insert(name);
                }
                None => found.computed = true,
            }
        }
        for call in body.dfs().filter(|node| is_method_call(*node, "groupby")) {
            if !receiver(call).is_some_and(|object| self.frames.contains(object.text())) {
                continue;
            }
            let options = keywords(call);
            let group = options
                .iter()
                .find(|(name, _)| name == "by")
                .map(|(_, value)| *value)
                .or_else(|| {
                    call.field(SynField::Arguments)?
                        .children()
                        .find(|arg| arg.is_named() && arg.kind() != SynKind::KeywordArgument)
                });
            match group.and_then(|key| self.names(key, 0)) {
                Some(names) => found.reads.extend(names),
                None => found.computed = true,
            }
        }
        found.computed |= body.dfs().any(|n| {
            n.kind() == SynKind::Call
                && n.field(SynField::Function).is_some_and(|f| {
                    f.kind() == SynKind::Attribute
                        && f.field(SynField::Attribute)
                            .is_some_and(|a| a.text() == "filter")
                        && f.field(SynField::Object)
                            .is_some_and(|o| self.frames.contains(o.text()))
                })
        });
    }

    /// Records the columns the returned frame gets from `.assign(...)` and `.join(...)`.
    fn returned_columns(&self, body: PyNode<'r>, found: &mut Found) {
        for returned in body
            .dfs()
            .filter(|n| n.kind() == SynKind::ReturnStatement)
            .filter_map(|r| r.named_children().next())
        {
            let computed = self.returned(returned, found, 0);
            found.computed |= computed;
        }
    }

    /// The names read as `frame.name`, without the methods the step calls.
    fn attributes(&self) -> Vec<String> {
        let Some(body) = self.function.field(SynField::Body) else {
            return Vec::new();
        };
        let names: BTreeSet<String> = body
            .dfs()
            .filter(|n| n.kind() == SynKind::Attribute)
            .filter(|n| {
                n.field(SynField::Object)
                    .is_some_and(|o| self.frames.contains(o.text()))
            })
            .filter(|n| {
                !n.parent().is_some_and(|p| {
                    p.kind() == SynKind::Call
                        && p.field(SynField::Function)
                            .is_some_and(|f| f.range() == n.range())
                })
            })
            .filter_map(|n| n.field(SynField::Attribute).map(|a| a.text().to_owned()))
            .collect();
        names.into_iter().collect()
    }

    /// Walks the returned expression from its last method call back to the frame, and records
    /// the columns that `.assign(...)` and `.join(...)` add. Returns whether a part of it adds
    /// columns with names the file computes.
    fn returned(&self, node: PyNode<'r>, found: &mut Found, depth: usize) -> bool {
        if depth > DEEPEST_NAME {
            return true;
        }
        match node.kind() {
            SynKind::ParenthesizedExpression => node
                .named_children()
                .next()
                .is_some_and(|inner| self.returned(inner, found, depth + 1)),
            SynKind::Identifier => {
                let name = node.text();
                if self.frames.contains(name) {
                    return false;
                }
                self.locals
                    .get(name)
                    .is_none_or(|value| self.returned(*value, found, depth + 1))
            }
            SynKind::Call => {
                let Some(target) = node
                    .field(SynField::Function)
                    .filter(|f| f.kind() == SynKind::Attribute)
                else {
                    return true;
                };
                let (Some(object), Some(method)) = (
                    target.field(SynField::Object),
                    target.field(SynField::Attribute),
                ) else {
                    return true;
                };
                let mut computed = self.returned(object, found, depth + 1);
                match method.text() {
                    "assign" => self.record(node, Way::Replace, found),
                    "join" => {
                        let argument = node
                            .field(SynField::Arguments)
                            .and_then(|a| a.named_children().next());
                        computed |= argument.is_none_or(|a| self.joined_frame(a, found, 0));
                    }
                    _ => {}
                }
                computed
            }
            _ => true,
        }
    }

    /// The frame passed to `.join(...)`: a frame of new columns from `.assign(...)`, or
    /// something whose column names the file computes.
    fn joined_frame(&self, node: PyNode<'r>, found: &mut Found, depth: usize) -> bool {
        if depth > DEEPEST_NAME {
            return true;
        }
        if node.kind() == SynKind::Identifier {
            return self
                .locals
                .get(node.text())
                .is_none_or(|value| self.joined_frame(*value, found, depth + 1));
        }
        if node.kind() == SynKind::ParenthesizedExpression {
            return node
                .named_children()
                .next()
                .is_none_or(|inner| self.joined_frame(inner, found, depth + 1));
        }
        if is_method_call(node, "assign") && is_new_frame(node) {
            self.record(node, Way::Join, found);
            return false;
        }
        let kept = node
            .field(SynField::Function)
            .filter(|f| f.kind() == SynKind::Attribute)
            .filter(|f| {
                f.field(SynField::Attribute)
                    .is_some_and(|a| KEEPS_COLUMNS.contains(&a.text()))
            })
            .and_then(|f| f.field(SynField::Object));
        kept.is_none_or(|object| self.joined_frame(object, found, depth + 1))
    }

    /// Records the keyword names of one `.assign(...)` call as columns.
    fn record(&self, assign: PyNode<'r>, way: Way, found: &mut Found) {
        for (name, value) in keywords(assign) {
            found.formulas.push(self.formula(&name, lambda_body(value)));
            Self::record_write(name, value, way, found);
        }
    }

    fn record_write(name: String, node: PyNode<'r>, way: Way, found: &mut Found) {
        found.writes.push(Write {
            name,
            line: Self::line(node),
            span: node.range(),
            way,
        });
    }

    fn formula(&self, name: &str, value: PyNode<'r>) -> Formula {
        Formula {
            name: name.to_owned(),
            text: self.canonical(value, 0),
        }
    }

    /// The formula as text that is equal for equal formulas: local names are replaced by what
    /// they stand for, a column read is written `col[name]`, and the terms of a sum are sorted.
    fn canonical(&self, node: PyNode<'r>, depth: usize) -> String {
        if depth > DEEPEST_NAME {
            return node.text().to_owned();
        }
        if let Some(name) = col_name(node) {
            return format!("col[{name}]");
        }
        match node.kind() {
            SynKind::Comment => String::new(),
            SynKind::Identifier => match self.locals.get(node.text()) {
                Some(value) => self.canonical(*value, depth + 1),
                None => node.text().to_owned(),
            },
            SynKind::ParenthesizedExpression => node
                .named_children()
                .next()
                .map_or_else(String::new, |inner| self.canonical(inner, depth + 1)),
            SynKind::Subscript => match self.frame_index(node).and_then(|i| self.names(i, 0)) {
                Some(names) => format!("col[{}]", names.join(",")),
                None => self.joined_children(node, depth),
            },
            SynKind::BinaryOperator => {
                let operator = node.field(SynField::Operator).map(|o| o.text().to_owned());
                if let Some(commutative) = operator.as_deref().filter(|o| matches!(*o, "+" | "*")) {
                    let mut terms = Vec::new();
                    self.terms(node, commutative, depth, &mut terms);
                    terms.sort();
                    return format!("({})", terms.join(&format!(" {commutative} ")));
                }
                match (
                    node.field(SynField::Left),
                    node.field(SynField::Right),
                    operator,
                ) {
                    (Some(left), Some(right), Some(operator)) => format!(
                        "({} {operator} {})",
                        self.canonical(left, depth + 1),
                        self.canonical(right, depth + 1)
                    ),
                    _ => self.joined_children(node, depth),
                }
            }
            _ if node.is_leaf() || node.kind() == SynKind::String => node.text().to_owned(),
            _ => self.joined_children(node, depth),
        }
    }

    fn joined_children(&self, node: PyNode<'r>, depth: usize) -> String {
        node.children()
            .map(|child| self.canonical(child, depth + 1))
            .collect()
    }

    /// The terms of `a + b + c`, or of `a * b * c`, each in canonical form.
    fn terms(&self, node: PyNode<'r>, operator: &str, depth: usize, terms: &mut Vec<String>) {
        let inner = if node.kind() == SynKind::ParenthesizedExpression {
            node.named_children().next()
        } else {
            None
        };
        let node = inner.unwrap_or(node);
        let local = (node.kind() == SynKind::Identifier)
            .then(|| self.locals.get(node.text()))
            .flatten();
        let node = local.unwrap_or(&node);
        let same = node.kind() == SynKind::BinaryOperator
            && node
                .field(SynField::Operator)
                .is_some_and(|o| o.text() == operator);
        match (
            same,
            node.field(SynField::Left),
            node.field(SynField::Right),
        ) {
            (true, Some(left), Some(right)) if depth <= DEEPEST_NAME => {
                self.terms(left, operator, depth + 1, terms);
                self.terms(right, operator, depth + 1, terms);
            }
            _ => terms.push(self.canonical(*node, depth + 1)),
        }
    }
}

/// How many columns the name of a chain link lists before it ends in `...`.
pub(super) const NAMED_COLUMNS: usize = 3;

/// Whether `node` is a call of `pd.col`.
pub(super) fn is_col_call(node: PyNode<'_>) -> bool {
    node.kind() == SynKind::Call
        && node
            .field(SynField::Function)
            .is_some_and(|f| matches!(f.text(), "pd.col" | "pandas.col"))
}

/// The column that `pd.col("name")` names. `None` for any other node, and for a name the file
/// computes.
pub(super) fn col_name(node: PyNode<'_>) -> Option<String> {
    if !is_col_call(node) {
        return None;
    }
    let arguments = node.field(SynField::Arguments)?;
    let mut arguments = arguments.named_children();
    let name = arguments.next().filter(|a| a.kind() == SynKind::String)?;
    arguments
        .next()
        .is_none()
        .then(|| python_string_literal(name))
        .flatten()
}

/// The one parameter of a lambda, as `d` in `lambda d: d["a"] * 2`.
pub(super) fn lambda_parameter(lambda: PyNode<'_>) -> Option<String> {
    let parameters = lambda.field(SynField::Parameters)?;
    let mut parameters = parameters.named_children();
    let only = parameters
        .next()
        .filter(|p| p.kind() == SynKind::Identifier)?;
    parameters.next().is_none().then(|| only.text().to_owned())
}

/// The parameters of the lambdas that an `.assign(...)` call passes as column values. pandas
/// calls each of them with the frame.
pub(super) fn lambda_frames(assign: PyNode<'_>) -> Vec<String> {
    keywords(assign)
        .iter()
        .filter(|(_, value)| value.kind() == SynKind::Lambda)
        .filter_map(|(_, value)| lambda_parameter(*value))
        .collect()
}

/// What a column value computes: the body of a lambda, or the value itself.
pub(super) fn lambda_body(value: PyNode<'_>) -> PyNode<'_> {
    (value.kind() == SynKind::Lambda)
        .then(|| value.field(SynField::Body))
        .flatten()
        .unwrap_or(value)
}

/// The name a chain starts at, as `orders` in `orders.assign(...).assign(...)`.
pub(super) fn chain_start(call: PyNode<'_>) -> Option<String> {
    let mut object = receiver(call)?;
    while object.kind() == SynKind::Call {
        let below = receiver(object)?;
        object = below;
    }
    (object.kind() == SynKind::Identifier).then(|| object.text().to_owned())
}

/// Whether `node` is the call `something.method(...)`.
pub(super) fn is_method_call(node: PyNode<'_>, method: &str) -> bool {
    node.kind() == SynKind::Call
        && node.field(SynField::Function).is_some_and(|f| {
            f.kind() == SynKind::Attribute
                && f.field(SynField::Attribute)
                    .is_some_and(|a| a.text() == method)
        })
}

/// Whether an `.assign(...)` call starts from a frame with no columns, as in
/// `pd.DataFrame(index=frame.index).assign(...)`.
pub(super) fn is_new_frame(assign: PyNode<'_>) -> bool {
    assign
        .field(SynField::Function)
        .and_then(|f| f.field(SynField::Object))
        .is_some_and(|object| {
            object.kind() == SynKind::Call
                && object
                    .field(SynField::Function)
                    .is_some_and(|f| f.text().rsplit('.').next() == Some("DataFrame"))
        })
}

/// The `name=value` arguments of a call.
pub(super) fn keywords(call: PyNode<'_>) -> Vec<(String, PyNode<'_>)> {
    let Some(arguments) = call.field(SynField::Arguments) else {
        return Vec::new();
    };
    arguments
        .children()
        .filter(|a| a.kind() == SynKind::KeywordArgument)
        .filter_map(|a| {
            Some((
                a.field(SynField::Name)?.text().to_owned(),
                a.field(SynField::Value)?,
            ))
        })
        .collect()
}

/// Whether a formula computes something from a column. A bare column read does not.
pub(super) fn is_computation(text: &str) -> bool {
    let reads = text.matches("col[").count();
    let bare = text.starts_with("col[") && text.ends_with(']') && reads == 1;
    reads > 0 && !bare
}
