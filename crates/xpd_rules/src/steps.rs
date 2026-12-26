//! Reads pipelines of steps: functions that take a frame and return it with columns added.
//!
//! A pipeline is a function that passes one frame through other functions of the same module,
//! as `frame.pipe(a).pipe(b)` or as `frame = a(frame)` followed by `frame = b(frame)` or
//! `return b(frame)`. Each of those functions is a step. A step reads columns with
//! `frame["name"]` and `pd.col("name")` and adds them with `.assign(name=...)`, with
//! `frame.join(...)`, or with `frame["name"] = ...`. The names are read from the source, so the
//! columns each step needs from an earlier step are known without running anything.
//!
//! A method chain is a pipeline too. Each `.assign(...)` of a chain with two or more steps is a
//! step, in a function or in a statement of the module, as in
//! `orders.assign(gross=...).assign(share=...)`.

mod columns;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use xpd_python::query::code_children;
use xpd_python::{PyNode, SynField, SynKind};

use crate::optimize::branches::{arms, exclusive, terminating_arm_ranges};
use columns::{Reader, StepBody, Way, Write, is_method_call, is_new_frame};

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

/// A step in the order that its function runs the steps.
struct OrderedStep<'r> {
    id: usize,
    step: StepRef<'r>,
    /// The steps that the same frame passes through before this one, by `id`.
    earlier: BTreeSet<usize>,
}

/// A step that reads columns an earlier step adds.
#[derive(Debug, Clone)]
pub struct Link {
    pub from: String,
    pub to: String,
    pub columns: Vec<String>,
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
    for stmt in code_children(root) {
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
                if let Some(assign) = code_children(stmt)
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
            code_children(params)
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
        SynKind::TypedParameter => code_children(param).next()?,
        SynKind::DefaultParameter | SynKind::TypedDefaultParameter => {
            param.field(SynField::Name)?
        }
        _ => return None,
    };
    (name.kind() == SynKind::Identifier).then(|| name.text().to_owned())
}

/// The pipelines of an already-parsed Python module. Empty when the module has none.
pub fn read_parsed(root: PyNode<'_>) -> Vec<Pipeline> {
    let Module {
        functions,
        assignments,
    } = python_module(root);
    let functions: BTreeMap<String, Function<'_>> = (functions.into_iter())
        .map(|function| (function.name.clone(), function))
        .collect();
    let constants: BTreeMap<String, PyNode<'_>> = assignments.into_iter().collect();
    let mut orders: Vec<(&str, &Function<'_>, Vec<OrderedStep<'_>>)> = functions
        .iter()
        .filter_map(|(name, function)| {
            let body = function.definition.field(SynField::Body)?;
            let order = step_order(body, Some(name), &functions);
            Some((name.as_str(), function, order))
        })
        .collect();
    let statements: Vec<(PyNode<'_>, Vec<OrderedStep<'_>>)> = root
        .children()
        .filter(|statement| statement.kind() == SynKind::ExpressionStatement)
        .map(|statement| {
            let order = step_order(statement, None, &functions);
            (statement, order)
        })
        .filter(|(_, order)| {
            order.len() >= MIN_STEPS && order.iter().any(|s| matches!(s.step, StepRef::Link(_)))
        })
        .collect();
    let run_as_step: BTreeSet<String> = orders
        .iter()
        .flat_map(|(_, _, order)| order)
        .chain(statements.iter().flat_map(|(_, order)| order))
        .filter_map(|step| match &step.step {
            StepRef::Function(name) => Some(name.clone()),
            StepRef::Link(_) => None,
        })
        .collect();
    for (name, _, order) in &mut orders {
        if run_as_step.contains(*name) {
            order.retain(|step| matches!(step.step, StepRef::Function(..)));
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

/// One place in a function that runs a step.
struct Application<'r> {
    at: usize,
    step: StepRef<'r>,
    call: PyNode<'r>,
}

/// The steps that the code in `body` passes a frame through, in the order they run: the module
/// functions, and the `.assign(...)` links of each method chain with two or more steps. `own`
/// is the function that holds `body`, which is no step of itself.
fn step_order<'r>(
    body: PyNode<'r>,
    own: Option<&str>,
    functions: &BTreeMap<String, Function<'r>>,
) -> Vec<OrderedStep<'r>> {
    let is_step = |name: &str| functions.contains_key(name) && own != Some(name);
    let mut found: Vec<Application<'r>> = Vec::new();
    let mut returned: Vec<(Application<'r>, String)> = Vec::new();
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
            if steps >= MIN_STEPS {
                found.extend(
                    chain
                        .into_iter()
                        .filter(|c| is_link(*c))
                        .filter_map(|call| {
                            let at = call.field(SynField::Arguments)?.range().start;
                            let step = StepRef::Link(call);
                            Some(Application { at, step, call })
                        }),
                );
            }
        }
        let Some(target) = call.field(SynField::Function) else {
            continue;
        };
        let function = |name: PyNode<'r>| Application {
            at: name.range().start,
            step: StepRef::Function(name.text().to_owned()),
            call,
        };
        if target.kind() == SynKind::Attribute {
            if let Some(step) = piped_step(call).filter(|step| is_step(step.text())) {
                found.push(function(step));
            }
        } else if target.kind() == SynKind::Identifier && is_step(target.text()) {
            let heads_chain = call.parent().is_some_and(|p| {
                p.kind() == SynKind::Attribute
                    && p.field(SynField::Attribute)
                        .is_some_and(|a| a.text() == "pipe")
            });
            let passed = first_argument(call).filter(|f| f.kind() == SynKind::Identifier);
            let reassigns = call.parent().is_some_and(|p| {
                let left = p
                    .field(SynField::Left)
                    .filter(|l| l.kind() == SynKind::Identifier);
                p.kind() == SynKind::Assignment
                    && left.zip(passed).is_some_and(|(l, f)| l.text() == f.text())
            });
            if heads_chain || reassigns {
                found.push(function(target));
                reassigned.extend(passed.filter(|_| reassigns).map(|f| f.text().to_owned()));
            } else if let Some(frame) = passed.filter(|_| {
                call.parent()
                    .is_some_and(|p| p.kind() == SynKind::ReturnStatement)
            }) {
                returned.push((function(target), frame.text().to_owned()));
            }
        }
    }
    found.extend(
        (returned.into_iter())
            .filter(|(_, frame)| reassigned.contains(frame))
            .map(|(application, _)| application),
    );
    found.sort_by_key(|application| application.at);
    let earlier = earlier_steps(body, &found);
    merged(found, &earlier)
}

/// The steps of `found`, where a function that runs on several frames, or in several branches,
/// is one step. `earlier` holds the steps that ran on the frame of each one before it.
fn merged<'r>(found: Vec<Application<'r>>, earlier: &[BTreeSet<usize>]) -> Vec<OrderedStep<'r>> {
    let mut order: Vec<OrderedStep<'r>> = Vec::new();
    let mut place_of: Vec<usize> = Vec::with_capacity(found.len());
    for (application, before) in found.into_iter().zip(earlier) {
        let before: BTreeSet<usize> = before.iter().map(|index| place_of[*index]).collect();
        let known = order.iter().rposition(|known| {
            matches!((&known.step, &application.step),
                (StepRef::Function(known), StepRef::Function(name)) if known == name)
        });
        if let Some(known) = known.filter(|known| !before.contains(known)) {
            let before = before.into_iter().filter(|place| *place < known);
            order[known].earlier.extend(before);
            place_of.push(known);
        } else {
            place_of.push(order.len());
            order.push(OrderedStep {
                id: order.len(),
                step: application.step,
                earlier: before,
            });
        }
    }
    order
}

/// For each step of `found`, the steps that its frame passed through before it.
fn earlier_steps<'r>(body: PyNode<'r>, found: &[Application<'r>]) -> Vec<BTreeSet<usize>> {
    enum Event<'r> {
        Step(usize),
        Binding(PyNode<'r>, PyNode<'r>),
    }
    let mut events: Vec<(usize, Event<'r>)> = (found.iter().enumerate())
        .map(|(index, application)| (application.at, Event::Step(index)))
        .collect();
    events.extend(
        body.dfs()
            .filter(|node| node.kind() == SynKind::Assignment)
            .filter_map(|node| {
                let left = node.field(SynField::Left)?;
                let right = node.field(SynField::Right)?;
                (left.kind() == SynKind::Identifier)
                    .then(|| (node.range().end, Event::Binding(left, right)))
            }),
    );
    events.sort_by_key(|(at, _)| *at);
    let paths: Vec<_> = (found.iter())
        .map(|application| {
            (
                arms(application.call, body),
                terminating_arm_ranges(application.call, body),
            )
        })
        .collect();
    let mut frames = Frames {
        by_call: (found.iter().enumerate())
            .map(|(index, application)| (application.call.index(), index))
            .collect(),
        by_name: BTreeMap::new(),
    };
    let mut earlier = vec![BTreeSet::new(); found.len()];
    for (_, event) in events {
        match event {
            Event::Step(index) => {
                let call = found[index].call;
                let mut before = frames.input_steps(call);
                before.retain(|other| {
                    let (arms_of, terminating) = &paths[*other];
                    *other < index
                        && !exclusive(arms_of, terminating, &paths[index].0, call.range())
                });
                earlier[index] = before;
            }
            Event::Binding(name, value) => {
                let steps = frames.steps(value);
                let conditional = !arms(name, body).is_empty();
                let known = frames.by_name.entry(name.text()).or_default();
                if !conditional {
                    known.clear();
                }
                known.extend(steps);
            }
        }
    }
    earlier
}

/// The steps that each frame has passed through so far.
struct Frames<'r> {
    by_call: BTreeMap<u32, usize>,
    by_name: BTreeMap<&'r str, BTreeSet<usize>>,
}

impl<'r> Frames<'r> {
    /// The steps that made the value of `node`.
    fn steps(&self, node: PyNode<'r>) -> BTreeSet<usize> {
        let object = match node.kind() {
            SynKind::Identifier => {
                return self.by_name.get(node.text()).cloned().unwrap_or_default();
            }
            SynKind::Call => {
                let mut steps = self.input_steps(node);
                steps.extend(self.by_call.get(&node.index()));
                return steps;
            }
            SynKind::ParenthesizedExpression => code_children(node).next(),
            SynKind::Attribute => node.field(SynField::Object),
            SynKind::Subscript => node.field(SynField::Value),
            _ => None,
        };
        object.map_or_else(BTreeSet::new, |object| self.steps(object))
    }

    /// The steps that made the frame that `call` works on: the object of a method, or the first
    /// argument of a function.
    fn input_steps(&self, call: PyNode<'r>) -> BTreeSet<usize> {
        let frame = match call.field(SynField::Function) {
            Some(function) if function.kind() == SynKind::Attribute => {
                function.field(SynField::Object)
            }
            _ => first_argument(call),
        };
        frame.map_or_else(BTreeSet::new, |frame| self.steps(frame))
    }
}

fn first_argument(call: PyNode<'_>) -> Option<PyNode<'_>> {
    code_children(call.field(SynField::Arguments)?).next()
}

/// The function that `call` pipes a frame through, when `call` is `frame.pipe(step, ...)`.
fn piped_step(call: PyNode<'_>) -> Option<PyNode<'_>> {
    if !is_method_call(call, "pipe") {
        return None;
    }
    let first = first_argument(call)?;
    (first.kind() == SynKind::Identifier).then_some(first)
}

/// Whether a method is called on the result of `call`, so that `call` is not the last call of
/// its chain.
fn heads_method_chain(call: PyNode<'_>) -> bool {
    let mut object = call;
    while let Some(around) = object
        .parent()
        .filter(|around| around.kind() == SynKind::ParenthesizedExpression)
    {
        object = around;
    }
    object.parent().is_some_and(|attribute| {
        attribute.kind() == SynKind::Attribute
            && attribute
                .field(SynField::Object)
                .is_some_and(|o| o.range() == object.range())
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
        let inner = code_children(object).next()?;
        object = inner;
    }
    Some(object)
}

/// Reads the steps of one pipeline and compares them.
fn pipeline<'r>(
    name: &str,
    line: usize,
    order: &[OrderedStep<'r>],
    functions: &BTreeMap<String, Function<'r>>,
    constants: &BTreeMap<String, PyNode<'r>>,
) -> Pipeline {
    let (mut bodies, places): (Vec<StepBody>, Vec<&OrderedStep<'r>>) = order
        .iter()
        .filter_map(|ordered| {
            let body = match &ordered.step {
                StepRef::Function(step) => {
                    Reader::new(step, functions.get(step)?, constants).map(Reader::read)?
                }
                StepRef::Link(call) => Reader::for_link(call, constants).read_link(),
            };
            Some((body, ordered))
        })
        .unzip();
    let follows =
        |later: usize, earlier: usize| places[later].earlier.contains(&places[earlier].id);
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
                .filter(|(at, w)| w.name == *column && (follows(index, *at) || follows(*at, index)))
                .collect();
            if let Some((from, _)) = writers.iter().rev().find(|(at, _)| follows(index, *at)) {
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
        findings.extend(joined_again(index, &bodies, follows));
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

/// A column that the step at `index` joins and an earlier step of its frame added already.
fn joined_again(
    index: usize,
    bodies: &[StepBody],
    follows: impl Fn(usize, usize) -> bool,
) -> Vec<OrderFinding> {
    let body = &bodies[index];
    let mut findings = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for write in body.writes.iter().filter(|w| w.way == Way::Join) {
        let earlier = (bodies[..index].iter().enumerate())
            .filter(|(at, _)| follows(index, *at))
            .map(|(_, body)| body)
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
