//! Reads pipelines of steps: functions that take a frame and return it with columns added.
//!
//! A pipeline is a function that passes one frame through other functions of the same module,
//! as `frame.pipe(a).pipe(b)` or as `frame = a(frame)` followed by `frame = b(frame)` or
//! `return b(frame)`. Each of those functions is a step. A step reads columns with `frame["name"]` and `pd.col("name")` and
//! adds them with `.assign(name=...)`, with `frame.join(...)`, or with `frame["name"] = ...`.
//! The names are read from the source, so the columns each step needs from an earlier step are
//! known without running anything.
//!
//! A method chain is a pipeline too. Each `.assign(...)` of a chain with two or more steps is a
//! step, in a function or in a statement of the module, as in
//! `orders.assign(gross=...).assign(share=...)`.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use xpd_python::query::python_string_literal;
use xpd_python::{PyNode, SynField, SynKind};

/// Methods that keep the columns of the frame they are called on.
const KEEPS_COLUMNS: &[&str] = &["astype", "clip", "fillna", "mask", "round", "where"];

/// How deep a name is followed through the names it stands for.
const DEEPEST_NAME: usize = 16;

/// The pipeline-order rules of the `pandas` pack that this reader proves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OrderRule {
    /// A step reads a column that a later step joins, so the read raises `KeyError`.
    ReadsLaterColumn,
    /// A step joins a column that an earlier step added, so the join raises.
    JoinsExistingColumn,
}

impl OrderRule {
    /// The rule name under `rules/pandas/`.
    pub fn rule_name(self) -> &'static str {
        match self {
            Self::ReadsLaterColumn => "step-reads-later-column",
            Self::JoinsExistingColumn => "step-joins-existing-column",
        }
    }
}

/// A step order that raises when the pipeline runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderFinding {
    pub rule: OrderRule,
    pub line: usize,
    /// The bytes of the step name, or of the joined column, that the finding points at.
    pub span: Range<usize>,
    pub message: String,
}

/// One pipeline and its steps, in the order they run.
#[derive(Debug, Clone)]
pub struct Pipeline {
    /// The function that runs the steps, or the name a module statement assigns its chain to.
    pub name: String,
    pub line: usize,
    pub steps: Vec<Step>,
    pub links: Vec<Link>,
    pub findings: Vec<OrderFinding>,
    /// The columns the steps read that no earlier step adds, so the frame the pipeline starts
    /// from must have them. They are the columns to read from a file, as `columns=` of
    /// `read_parquet`.
    pub source: Vec<String>,
}

impl Pipeline {
    /// Whether `source` holds every column the pipeline reads. A step with computed names reads
    /// columns that the file does not name.
    pub fn source_is_complete(&self) -> bool {
        !self.steps.iter().any(|step| step.computed)
    }

    /// The steps that share no column with another step, so they can run anywhere. A step with
    /// computed names is left out, because not all of its columns are known.
    pub fn free_steps(&self) -> Vec<&str> {
        let shares = |a: &Step, b: &Step| {
            a.writes
                .iter()
                .any(|w| b.reads.contains(w) || b.writes.contains(w))
                || b.writes.iter().any(|w| a.reads.contains(w))
        };
        self.steps
            .iter()
            .filter(|step| !step.computed)
            .filter(|step| {
                !self
                    .steps
                    .iter()
                    .any(|other| !std::ptr::eq(other, *step) && shares(step, other))
            })
            .map(|step| step.name.as_str())
            .collect()
    }
}

/// One step of a pipeline.
#[derive(Debug, Clone)]
pub struct Step {
    /// The name of the function, or the call of a chain link, as in `.assign(gross)`.
    pub name: String,
    pub kind: StepKind,
    pub line: usize,
    /// The bytes of the function name, or of the `assign` of a link.
    span: Range<usize>,
    /// The columns the step reads by name.
    pub reads: Vec<String>,
    /// The columns the step adds by name.
    pub writes: Vec<String>,
    /// The step also reads or adds columns whose names the file computes.
    pub computed: bool,
    /// Names read as `frame.name`, which are columns when another step adds them.
    attributes: Vec<String>,
}

impl Step {
    /// The step as a message names it: `totals()` for a function, `.assign(gross)` for a link.
    fn shown(&self) -> String {
        self.kind.shown(&self.name)
    }
}

/// What a step is in the code of its pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    /// A function of the module.
    Function,
    /// One `.assign(...)` call of a method chain.
    Link,
}

impl StepKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Link => "link",
        }
    }

    /// A step of this kind as a message names it.
    fn shown(self, name: &str) -> String {
        match self {
            Self::Function => format!("{name}()"),
            Self::Link => name.to_owned(),
        }
    }
}

/// One step as the code of a pipeline names it.
enum StepRef<'r> {
    /// A function of the module, by name.
    Function(String),
    /// One `.assign(...)` call of a method chain.
    Link(PyNode<'r>),
}

/// A step that reads columns an earlier step adds.
#[derive(Debug, Clone)]
pub struct Link {
    pub from: String,
    pub to: String,
    pub columns: Vec<String>,
}

/// How a step adds a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// `frame.join(new)`, which raises when the column exists.
    Join,
    /// `frame.assign(name=...)` or `frame["name"] = ...`, which replaces a column that exists.
    Replace,
}

/// One column a step adds.
#[derive(Debug)]
struct Write {
    name: String,
    line: usize,
    span: Range<usize>,
    way: Way,
}

/// The formula of one column a step adds.
#[derive(Debug)]
struct Formula {
    name: String,
    /// The formula with local names replaced, a column read written `col[name]`, and the terms
    /// of each sum sorted.
    text: String,
}

/// What reading one step function has found so far.
#[derive(Debug, Default)]
struct Found {
    reads: BTreeSet<String>,
    writes: Vec<Write>,
    formulas: Vec<Formula>,
    /// The step reads or adds columns whose names the file computes.
    computed: bool,
}

/// What one step does, before the steps are compared.
#[derive(Debug)]
struct StepBody {
    step: Step,
    writes: Vec<Write>,
    formulas: Vec<Formula>,
}

/// A function at the top of a Python module.
struct Function<'r> {
    name: String,
    /// The `def`, without its decorators.
    definition: PyNode<'r>,
    /// The names of its parameters, in order. `*args` and `**kwargs` are left out.
    parameters: Vec<String>,
}

/// The functions and the `name = value` statements at the top of a Python module, in the order
/// of the file.
#[derive(Default)]
struct Module<'r> {
    functions: Vec<Function<'r>>,
    /// Each assigned name with its value.
    assignments: Vec<(String, PyNode<'r>)>,
}

/// What the top of the Python module in `root` defines.
fn python_module(root: PyNode<'_>) -> Module<'_> {
    let mut module = Module::default();
    for stmt in root.named_children() {
        match stmt.kind() {
            SynKind::FunctionDefinition => module.functions.extend(top_function(stmt)),
            SynKind::DecoratedDefinition => {
                if let Some(def) = stmt
                    .field(SynField::Definition)
                    .filter(|def| def.kind() == SynKind::FunctionDefinition)
                {
                    module.functions.extend(top_function(def));
                }
            }
            SynKind::ExpressionStatement => {
                if let Some(assign) = stmt
                    .named_children()
                    .next()
                    .filter(|n| n.kind() == SynKind::Assignment)
                    && let Some(left) = assign
                        .field(SynField::Left)
                        .filter(|l| l.kind() == SynKind::Identifier)
                    && let Some(right) = assign.field(SynField::Right)
                {
                    module.assignments.push((left.text().to_owned(), right));
                }
            }
            _ => {}
        }
    }
    module
}

fn top_function(definition: PyNode<'_>) -> Option<Function<'_>> {
    let name = definition.field(SynField::Name)?.text().to_owned();
    let parameters = definition
        .field(SynField::Parameters)
        .map_or_default(|params| {
            params
                .named_children()
                .filter_map(|param| plain_parameter_name(param))
                .collect()
        });
    Some(Function {
        name,
        definition,
        parameters,
    })
}

/// The name of a parameter that is neither `*args` nor `**kwargs`.
fn plain_parameter_name(param: PyNode<'_>) -> Option<String> {
    let name = match param.kind() {
        SynKind::Identifier => param,
        SynKind::TypedParameter => param.named_children().next()?,
        SynKind::DefaultParameter | SynKind::TypedDefaultParameter => {
            param.field(SynField::Name)?
        }
        _ => return None,
    };
    (name.kind() == SynKind::Identifier).then(|| name.text().to_owned())
}

/// The pipelines of an already-parsed Python module. Empty when the module has none.
pub fn read_parsed(root: PyNode<'_>) -> Vec<Pipeline> {
    let module = root;
    let Module {
        functions,
        assignments,
    } = python_module(root);
    let functions: BTreeMap<String, Function<'_>> = (functions.into_iter())
        .map(|function| (function.name.clone(), function))
        .collect();
    let constants: BTreeMap<String, PyNode<'_>> = assignments.into_iter().collect();
    let mut orders: Vec<(&str, &Function<'_>, Vec<StepRef<'_>>)> = functions
        .iter()
        .filter_map(|(name, function)| {
            let body = function.definition.field(SynField::Body)?;
            let order = step_order(body, Some(name), &functions, MIN_STEPS);
            Some((name.as_str(), function, order))
        })
        .collect();
    let statements: Vec<(PyNode<'_>, Vec<StepRef<'_>>)> = module
        .children()
        .filter(|statement| statement.kind() == SynKind::ExpressionStatement)
        .map(|statement| {
            let order = step_order(statement, None, &functions, MIN_STEPS);
            (statement, order)
        })
        .filter(|(_, order)| {
            order.len() >= MIN_STEPS && order.iter().any(|s| matches!(s, StepRef::Link(_)))
        })
        .collect();
    let run_as_step: BTreeSet<String> = orders
        .iter()
        .flat_map(|(_, _, order)| order)
        .chain(statements.iter().flat_map(|(_, order)| order))
        .filter_map(|step| match step {
            StepRef::Function(name) => Some(name.clone()),
            StepRef::Link(_) => None,
        })
        .collect();
    for (name, _, order) in &mut orders {
        if run_as_step.contains(*name) {
            order.retain(|step| matches!(step, StepRef::Function(..)));
        }
    }
    let mut pipelines: Vec<Pipeline> = orders
        .iter()
        .filter(|(_, _, order)| order.len() >= MIN_STEPS)
        .map(|(name, function, order)| {
            let line = function.definition.line();
            pipeline(name, line, order, &functions, &constants)
        })
        .collect();
    for (statement, order) in &statements {
        let name = simple_assignment(*statement).map_or_else(|| "(module)".to_owned(), |a| a.0);
        let line = statement.line();
        pipelines.push(pipeline(&name, line, order, &functions, &constants));
    }
    pipelines.sort_by_key(|p| p.line);
    pipelines
}

/// `name = value` as a statement of its own.
fn simple_assignment(statement: PyNode<'_>) -> Option<(String, PyNode<'_>)> {
    if statement.kind() != SynKind::ExpressionStatement {
        return None;
    }
    let assignment = statement
        .children()
        .find(|c| c.kind() == SynKind::Assignment)?;
    let left = assignment
        .field(SynField::Left)
        .filter(|l| l.kind() == SynKind::Identifier)?;
    Some((left.text().to_owned(), assignment.field(SynField::Right)?))
}

/// The fewest steps that make a pipeline, and the fewest links that make a chain of steps.
const MIN_STEPS: usize = 2;

/// The steps that the code in `body` passes a frame through, in the order they run: the module
/// functions, and the `.assign(...)` links of each method chain with two or more steps. `own`
/// is the function that holds `body`, which is no step of itself.
fn step_order<'r>(
    body: PyNode<'r>,
    own: Option<&str>,
    functions: &BTreeMap<String, Function<'r>>,
    minimum_chain_steps: usize,
) -> Vec<StepRef<'r>> {
    let is_step = |name: &str| functions.contains_key(name) && own != Some(name);
    let mut found: Vec<(usize, String)> = Vec::new();
    let mut links: Vec<(usize, PyNode<'r>)> = Vec::new();
    let mut returned: Vec<(usize, String, String)> = Vec::new();
    let mut reassigned: BTreeSet<String> = BTreeSet::new();
    for call in body.dfs().filter(|n| n.kind() == SynKind::Call) {
        if !heads_method_chain(call) {
            let chain = chain_calls(call);
            let is_link = |c: PyNode<'r>| is_method_call(c, "assign") && !is_new_frame(c);
            let steps = (chain.iter())
                .filter(|c| {
                    is_link(**c) || piped_step(**c).is_some_and(|step| is_step(step.text()))
                })
                .count();
            if steps >= minimum_chain_steps {
                links.extend(chain.into_iter().filter(|c| is_link(*c)).filter_map(|c| {
                    let at = c.field(SynField::Arguments)?.range().start;
                    Some((at, c))
                }));
            }
        }
        let Some(target) = call.field(SynField::Function) else {
            continue;
        };
        let first = call
            .field(SynField::Arguments)
            .and_then(|a| a.named_children().next());
        if target.kind() == SynKind::Attribute {
            if let Some(step) = piped_step(call).filter(|step| is_step(step.text())) {
                found.push((step.range().start, step.text().to_owned()));
            }
        } else if target.kind() == SynKind::Identifier && is_step(target.text()) {
            let heads_chain = call.parent().is_some_and(|p| {
                p.kind() == SynKind::Attribute
                    && p.field(SynField::Attribute)
                        .is_some_and(|a| a.text() == "pipe")
            });
            let reassigns = call.parent().is_some_and(|p| {
                let left = p
                    .field(SynField::Left)
                    .filter(|l| l.kind() == SynKind::Identifier);
                let passed = first.filter(|f| f.kind() == SynKind::Identifier);
                p.kind() == SynKind::Assignment
                    && left.zip(passed).is_some_and(|(l, f)| l.text() == f.text())
            });
            let passed = first.filter(|f| f.kind() == SynKind::Identifier);
            if heads_chain || reassigns {
                found.push((target.range().start, target.text().to_owned()));
                reassigned.extend(passed.filter(|_| reassigns).map(|f| f.text().to_owned()));
            } else if let Some(frame) = passed.filter(|_| {
                call.parent()
                    .is_some_and(|p| p.kind() == SynKind::ReturnStatement)
            }) {
                returned.push((
                    target.range().start,
                    target.text().to_owned(),
                    frame.text().to_owned(),
                ));
            }
        }
    }
    found.extend(
        (returned.into_iter())
            .filter(|(_, _, frame)| reassigned.contains(frame))
            .map(|(at, step, _)| (at, step)),
    );
    found.sort();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut order: Vec<(usize, StepRef<'r>)> = found
        .into_iter()
        .filter(|(_, name)| seen.insert(name.clone()))
        .map(|(at, name)| (at, StepRef::Function(name)))
        .collect();
    order.extend(
        links
            .into_iter()
            .map(|(at, link)| (at, StepRef::Link(link))),
    );
    order.sort_by_key(|(at, _)| *at);
    order.into_iter().map(|(_, step)| step).collect()
}

/// The function that `call` pipes a frame through, when `call` is `frame.pipe(step, ...)`.
fn piped_step(call: PyNode<'_>) -> Option<PyNode<'_>> {
    if !is_method_call(call, "pipe") {
        return None;
    }
    let first = call.field(SynField::Arguments)?.named_children().next()?;
    (first.kind() == SynKind::Identifier).then_some(first)
}

/// Whether a method is called on the result of `call`, so that `call` is not the last call of
/// its chain.
fn heads_method_chain(call: PyNode<'_>) -> bool {
    call.parent().is_some_and(|attribute| {
        attribute.kind() == SynKind::Attribute
            && attribute
                .field(SynField::Object)
                .is_some_and(|o| o.range() == call.range())
            && attribute
                .parent()
                .is_some_and(|outer| outer.kind() == SynKind::Call)
    })
}

/// The method calls of the chain that ends in `last`, from the first call to `last`.
fn chain_calls(last: PyNode<'_>) -> Vec<PyNode<'_>> {
    let mut calls = vec![last];
    let mut call = last;
    while let Some(object) = receiver(call).filter(|o| o.kind() == SynKind::Call) {
        calls.push(object);
        call = object;
    }
    calls.reverse();
    calls
}

/// What a method is called on: `frame` in `frame.assign(...)`, with any parentheses removed.
fn receiver(call: PyNode<'_>) -> Option<PyNode<'_>> {
    let target = call
        .field(SynField::Function)
        .filter(|f| f.kind() == SynKind::Attribute)?;
    let mut object = target.field(SynField::Object)?;
    while object.kind() == SynKind::ParenthesizedExpression {
        let inner = object.named_children().next()?;
        object = inner;
    }
    Some(object)
}

/// Reads the steps of one pipeline and compares them.
fn pipeline<'r>(
    name: &str,
    line: usize,
    order: &[StepRef<'r>],
    functions: &BTreeMap<String, Function<'r>>,
    constants: &BTreeMap<String, PyNode<'r>>,
) -> Pipeline {
    let mut bodies: Vec<StepBody> = order
        .iter()
        .filter_map(|step| match step {
            StepRef::Function(step) => {
                Reader::new(step, functions.get(step)?, constants).map(Reader::read)
            }
            StepRef::Link(call) => Some(Reader::for_link(call, constants).read_link()),
        })
        .collect();
    name_links_apart(&mut bodies);
    let added: BTreeSet<String> = bodies
        .iter()
        .flat_map(|b| b.writes.iter().map(|w| w.name.clone()))
        .collect();
    for body in &mut bodies {
        let step = &mut body.step;
        for name in step.attributes.iter().filter(|n| added.contains(*n)) {
            if !step.reads.contains(name) {
                step.reads.push(name.clone());
            }
        }
        step.reads.sort();
    }
    let mut findings: Vec<OrderFinding> = Vec::new();
    let mut links: BTreeMap<(usize, usize), BTreeSet<String>> = BTreeMap::new();
    for (index, body) in bodies.iter().enumerate() {
        for column in &body.step.reads {
            let writers: Vec<(usize, &Write)> = bodies
                .iter()
                .enumerate()
                .flat_map(|(at, b)| b.writes.iter().map(move |w| (at, w)))
                .filter(|(at, w)| w.name == *column && *at != index)
                .collect();
            if let Some((from, _)) = writers.iter().rev().find(|(at, _)| *at < index) {
                links
                    .entry((*from, index))
                    .or_default()
                    .insert(column.clone());
            } else if let Some((later, write)) = writers.first()
                && write.way == Way::Join
            {
                findings.push(OrderFinding {
                    rule: OrderRule::ReadsLaterColumn,
                    line: body.step.line,
                    span: body.step.span.clone(),
                    message: format!(
                        "{} reads the column {column}, which {} adds later in {name}(). The read raises KeyError. Move {} after {}.",
                        body.step.shown(), bodies[*later].step.shown(), body.step.shown(), bodies[*later].step.shown()
                    ),
                });
            }
        }
        findings.extend(joined_again(index, &bodies));
    }
    let source = source_columns(&bodies);
    let links = links
        .into_iter()
        .map(|((from, to), columns)| Link {
            from: bodies[from].step.name.clone(),
            to: bodies[to].step.name.clone(),
            columns: columns.into_iter().collect(),
        })
        .collect();
    let steps = bodies.into_iter().map(|body| body.step).collect();
    findings.sort_by_key(|f| (f.line, f.rule));
    Pipeline {
        name: name.to_owned(),
        line,
        steps,
        links,
        findings,
        source,
    }
}

/// Gives two links of one chain that add the same columns different names, by their lines.
fn name_links_apart(bodies: &mut [StepBody]) {
    let names: Vec<String> = bodies.iter().map(|b| b.step.name.clone()).collect();
    for body in bodies.iter_mut().filter(|b| b.step.kind == StepKind::Link) {
        if names.iter().filter(|name| **name == body.step.name).count() > 1 {
            body.step.name = format!("{} at line {}", body.step.name, body.step.line);
        }
    }
}

/// The columns the steps read that no earlier step adds. A column that a step both reads and
/// adds counts when its formula reads the column itself, as in `price=frame["price"] * 2`. In
/// any other case the step reads what it has just added.
fn source_columns(bodies: &[StepBody]) -> Vec<String> {
    let mut source: BTreeSet<String> = BTreeSet::new();
    for (index, body) in bodies.iter().enumerate() {
        for column in &body.step.reads {
            let adds = |b: &StepBody| b.writes.iter().any(|w| w.name == *column);
            let own = adds(body)
                && !(body.formulas.iter())
                    .any(|f| f.name == *column && f.text.contains(&format!("col[{column}]")));
            let joined_later = (bodies[index + 1..].iter()).any(|b| {
                b.writes
                    .iter()
                    .any(|w| w.name == *column && w.way == Way::Join)
            });
            if !own && !joined_later && !bodies[..index].iter().any(adds) {
                source.insert(column.clone());
            }
        }
    }
    source.into_iter().collect()
}

/// A column that the step at `index` joins and an earlier step added already.
fn joined_again(index: usize, bodies: &[StepBody]) -> Vec<OrderFinding> {
    let body = &bodies[index];
    let mut findings = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for write in body.writes.iter().filter(|w| w.way == Way::Join) {
        let earlier = bodies[..index]
            .iter()
            .find(|b| b.writes.iter().any(|w| w.name == write.name));
        if let Some(earlier) = earlier.filter(|_| seen.insert(&write.name)) {
            findings.push(OrderFinding {
                rule: OrderRule::JoinsExistingColumn,
                line: write.line,
                span: write.span.clone(),
                message: format!(
                    "{} joins the column {}, which {} added already. The join raises \"columns overlap\".",
                    body.step.shown(), write.name, earlier.step.shown()
                ),
            });
        }
    }
    findings
}

/// Reads one step: a function, or one `.assign(...)` link of a chain.
struct Reader<'r, 'a> {
    /// The name of the function, or the link as it is called, as in `.assign(gross)`.
    name: String,
    kind: StepKind,
    /// The function of a step, or the call of a link.
    function: &'a PyNode<'r>,
    constants: &'a BTreeMap<String, PyNode<'r>>,
    /// The frame parameter and the local names that stand for it or for a copy of it, and the
    /// parameter of each lambda that `.assign(...)` calls with the frame.
    frames: BTreeSet<String>,
    /// Local names with one assignment, and their values.
    locals: BTreeMap<String, PyNode<'r>>,
}

impl<'r, 'a> Reader<'r, 'a> {
    fn new(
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
    fn for_link(link: &'a PyNode<'r>, constants: &'a BTreeMap<String, PyNode<'r>>) -> Self {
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

    fn read(self) -> StepBody {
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
    fn read_link(self) -> StepBody {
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
const NAMED_COLUMNS: usize = 3;

/// Whether `node` is a call of `pd.col`.
fn is_col_call(node: PyNode<'_>) -> bool {
    node.kind() == SynKind::Call
        && node
            .field(SynField::Function)
            .is_some_and(|f| matches!(f.text(), "pd.col" | "pandas.col"))
}

/// The column that `pd.col("name")` names. `None` for any other node, and for a name the file
/// computes.
fn col_name(node: PyNode<'_>) -> Option<String> {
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
fn lambda_parameter(lambda: PyNode<'_>) -> Option<String> {
    let parameters = lambda.field(SynField::Parameters)?;
    let mut parameters = parameters.named_children();
    let only = parameters
        .next()
        .filter(|p| p.kind() == SynKind::Identifier)?;
    parameters.next().is_none().then(|| only.text().to_owned())
}

/// The parameters of the lambdas that an `.assign(...)` call passes as column values. pandas
/// calls each of them with the frame.
fn lambda_frames(assign: PyNode<'_>) -> Vec<String> {
    keywords(assign)
        .iter()
        .filter(|(_, value)| value.kind() == SynKind::Lambda)
        .filter_map(|(_, value)| lambda_parameter(*value))
        .collect()
}

/// What a column value computes: the body of a lambda, or the value itself.
fn lambda_body(value: PyNode<'_>) -> PyNode<'_> {
    (value.kind() == SynKind::Lambda)
        .then(|| value.field(SynField::Body))
        .flatten()
        .unwrap_or(value)
}

/// The name a chain starts at, as `orders` in `orders.assign(...).assign(...)`.
fn chain_start(call: PyNode<'_>) -> Option<String> {
    let mut object = receiver(call)?;
    while object.kind() == SynKind::Call {
        let below = receiver(object)?;
        object = below;
    }
    (object.kind() == SynKind::Identifier).then(|| object.text().to_owned())
}

/// Whether `node` is the call `something.method(...)`.
fn is_method_call(node: PyNode<'_>, method: &str) -> bool {
    node.kind() == SynKind::Call
        && node.field(SynField::Function).is_some_and(|f| {
            f.kind() == SynKind::Attribute
                && f.field(SynField::Attribute)
                    .is_some_and(|a| a.text() == method)
        })
}

/// Whether an `.assign(...)` call starts from a frame with no columns, as in
/// `pd.DataFrame(index=frame.index).assign(...)`.
fn is_new_frame(assign: PyNode<'_>) -> bool {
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
fn keywords(call: PyNode<'_>) -> Vec<(String, PyNode<'_>)> {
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
fn is_computation(text: &str) -> bool {
    let reads = text.matches("col[").count();
    let bare = text.starts_with("col[") && text.ends_with(']') && reads == 1;
    reads > 0 && !bare
}
