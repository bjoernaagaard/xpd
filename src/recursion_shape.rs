//! The dataflow shape of loop recursions, recorded by `xpd index` as recursion tags for
//! `find(duplicates)` (dynd/xpd#127).
//!
//! A recursion is a loop over an index `t` that writes an array at `A[t]` from a value that
//! reads the same array at another offset, such as `A[t + 1]` in a backward pass. Its tag names
//! the loop direction, the offset carried between iterations, the constant index that seeds the
//! array before the loop (with `<-[-1]` when the seed copies another array at that index, so one
//! pass starts from the end of another), and the axes that the carried value is reduced over on
//! its way to the write: `backward:t+1:seed[-1]<-[-1]:reduce(last)` is the Kim smoother over a
//! Hamilton filter's output, whether it writes `(P[t] * s[t + 1]).sum(axis=1)` or
//! `P[t] @ s[t + 1]`. Only recursions whose carried value
//! passes through a reduction are tagged: they are the chain recursions of filters, smoothers
//! and backward induction, while a plain `x[t] = a * x[t - 1] + e[t]` is too common to say two
//! functions share a recipe.

use std::collections::{BTreeSet, HashMap};

use crate::python_ast::called_method_name;
use crate::syntax::{self, Node};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Forward,
    Backward,
}

/// The arrays a value reads, each at its offset from the loop index, and the axes it was
/// reduced over.
#[derive(Debug, Clone, Default)]
struct Flow {
    reads: BTreeSet<(String, i64)>,
    reduced: BTreeSet<String>,
}

impl Flow {
    fn merge(&mut self, other: &Self) {
        self.reads.extend(other.reads.iter().cloned());
        self.reduced.extend(other.reduced.iter().cloned());
    }

    fn carries(&self) -> bool {
        self.reads.iter().any(|(_, offset)| *offset != 0)
    }
}

fn integer(node: &Node<'_>) -> Option<i64> {
    match &*node.kind() {
        "integer" => node.text().replace('_', "").parse().ok(),
        "unary_operator" if node.field("operator").is_some_and(|o| o.text() == "-") => {
            integer(&node.field("argument")?).map(|n| -n)
        }
        "parenthesized_expression" => integer(&node.named_children().next()?),
        _ => None,
    }
}

/// The offset of an index expression from the loop index: `t` is 0, `t + 1` is 1.
fn offset(index: &Node<'_>, var: &str) -> Option<i64> {
    match &*index.kind() {
        "identifier" => (index.text() == var).then_some(0),
        "parenthesized_expression" => offset(&index.named_children().next()?, var),
        "binary_operator" => {
            let (left, right) = (index.field("left")?, index.field("right")?);
            let op = index.field("operator")?.text().into_owned();
            match op.as_str() {
                "+" => offset(&left, var)
                    .zip(integer(&right))
                    .or_else(|| offset(&right, var).zip(integer(&left)))
                    .map(|(base, step)| base + step),
                "-" => offset(&left, var)
                    .zip(integer(&right))
                    .map(|(base, step)| base - step),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The first index of a subscript, as `t - 1` in `A[t - 1, :, None]`.
fn first_index<'t>(subscript: &Node<'t>) -> Option<Node<'t>> {
    subscript.field("subscript")
}

/// The array a subscript reads: a name or a dotted attribute.
fn array_name(subscript: &Node<'_>) -> Option<String> {
    let value = subscript.field("value")?;
    matches!(&*value.kind(), "identifier" | "attribute").then(|| value.text().into_owned())
}

/// The axis label of a reduction: `first` for axis 0, `last` for axis 1 or -1.
fn axis_label(axis: Option<i64>) -> Option<String> {
    Some(match axis? {
        0 => "first".to_owned(),
        1 | -1 => "last".to_owned(),
        other => format!("axis{other}"),
    })
}

/// The loop index and direction of a `for` statement over `range`, `reversed(range(...))` or
/// `enumerate`.
fn loop_of(statement: &Node<'_>) -> Option<(String, Direction)> {
    let left = statement.field("left")?;
    let right = statement.field("right")?;
    if right.kind() != "call" {
        return None;
    }
    let callee = called_method_name(&right)?;
    let arguments: Vec<Node<'_>> = right
        .field("arguments")?
        .named_children()
        .filter(|a| !a.kind().contains("comment"))
        .collect();
    let var = match &*left.kind() {
        "identifier" => left.text().into_owned(),
        "pattern_list" | "tuple_pattern" if callee == "enumerate" => {
            let first = left.named_children().next()?;
            (first.kind() == "identifier").then(|| first.text().into_owned())?
        }
        _ => return None,
    };
    let direction = match callee.as_str() {
        "reversed"
            if arguments.len() == 1
                && arguments[0].kind() == "call"
                && called_method_name(&arguments[0]).as_deref() == Some("range") =>
        {
            Direction::Backward
        }
        "range" if arguments.len() == 3 && integer(&arguments[2]).is_some_and(|s| s < 0) => {
            Direction::Backward
        }
        "range" | "enumerate" => Direction::Forward,
        _ => return None,
    };
    Some((var, direction))
}

/// The dataflow of one loop body, statement by statement.
struct LoopFlow<'v> {
    var: &'v str,
    /// Names assigned in the loop body so far.
    locals: HashMap<String, Flow>,
    /// Arrays written at the loop index so far, with the flow of their latest value.
    arrays: HashMap<String, Flow>,
    /// Each recursion found: the array, its carried offset and the axes its value was reduced over.
    recursions: Vec<(String, i64, BTreeSet<String>)>,
}

impl LoopFlow<'_> {
    fn expression(&self, node: &Node<'_>) -> Flow {
        match &*node.kind() {
            "identifier" => {
                return self
                    .locals
                    .get(node.text().as_ref())
                    .cloned()
                    .unwrap_or_default();
            }
            "subscript" => {
                if let (Some(array), Some(at)) = (
                    array_name(node),
                    first_index(node).and_then(|i| offset(&i, self.var)),
                ) {
                    let mut flow = Flow::default();
                    if at == 0
                        && let Some(written) = self.arrays.get(&array)
                    {
                        flow.merge(written);
                    }
                    if let Some(local) = self.locals.get(&array) {
                        flow.merge(local);
                    }
                    flow.reads.insert((array, at));
                    return flow;
                }
            }
            "binary_operator" if node.field("operator").is_some_and(|o| o.text() == "@") => {
                let left = node
                    .field("left")
                    .map(|l| self.expression(&l))
                    .unwrap_or_default();
                let right = node
                    .field("right")
                    .map(|r| self.expression(&r))
                    .unwrap_or_default();
                let axis = if right.carries() {
                    Some(-1)
                } else if left.carries() {
                    Some(0)
                } else {
                    None
                };
                let mut flow = left;
                flow.merge(&right);
                flow.reduced.extend(axis_label(axis));
                return flow;
            }
            "call" => return self.call(node),
            _ => {}
        }
        let mut flow = Flow::default();
        for child in node.named_children() {
            flow.merge(&self.expression(&child));
        }
        flow
    }

    /// A call, as a reduction over an axis when it is `x.sum(axis=k)`, `np.sum(x, axis=k)`,
    /// `np.logaddexp.reduce(x)` or `logsumexp(x, axis=k)`.
    fn call(&self, call: &Node<'_>) -> Flow {
        let mut flow = Flow::default();
        for child in call.named_children() {
            flow.merge(&self.expression(&child));
        }
        let Some(function) = call.field("function") else {
            return flow;
        };
        let callee = called_method_name(call).unwrap_or_default();
        let axis = syntax::keyword_arg(call, "axis").as_ref().and_then(integer);
        let reduction = match callee.as_str() {
            "sum" | "logsumexp" | "nansum" => axis,
            "reduce"
                if function.kind() == "attribute"
                    && function
                        .field("object")
                        .is_some_and(|o| o.text().ends_with("logaddexp")) =>
            {
                Some(axis.unwrap_or(0))
            }
            _ => None,
        };
        flow.reduced.extend(axis_label(reduction));
        flow
    }

    /// Binds `target` to `flow`, and records a recursion when it writes an array at the loop
    /// index from a value that reads the same array at another offset.
    fn bind(&mut self, target: &Node<'_>, flow: &Flow, augmented: bool) {
        match &*target.kind() {
            "identifier" => {
                let name = target.text().into_owned();
                let mut value = if augmented {
                    self.locals.get(&name).cloned().unwrap_or_default()
                } else {
                    Flow::default()
                };
                value.merge(flow);
                self.locals.insert(name, value);
            }
            "pattern_list" | "tuple_pattern" => {
                for child in target.named_children() {
                    self.bind(&child, flow, augmented);
                }
            }
            "subscript" => {
                let (Some(array), Some(at)) = (
                    array_name(target),
                    first_index(target).and_then(|i| offset(&i, self.var)),
                ) else {
                    return;
                };
                let mut value = if augmented {
                    self.expression(target)
                } else {
                    Flow::default()
                };
                value.merge(flow);
                for (read, read_at) in &value.reads {
                    if *read == array && *read_at != at && !value.reduced.is_empty() {
                        self.recursions
                            .push((array.clone(), read_at - at, value.reduced.clone()));
                    }
                }
                if at == 0 {
                    self.arrays.insert(array, value);
                }
            }
            _ => {}
        }
    }

    fn statement(&mut self, statement: &Node<'_>) {
        match &*statement.kind() {
            "function_definition" | "class_definition" | "decorated_definition" => {}
            "expression_statement" => {
                for expression in statement.named_children() {
                    self.assignment(&expression);
                }
            }
            _ => {
                for child in statement.named_children() {
                    self.statement(&child);
                }
            }
        }
    }

    fn assignment(&mut self, expression: &Node<'_>) {
        let augmented = match &*expression.kind() {
            "assignment" => false,
            "augmented_assignment" => true,
            _ => return,
        };
        let (Some(left), Some(right)) = (expression.field("left"), expression.field("right"))
        else {
            return;
        };
        if right.kind() == "assignment" {
            self.assignment(&right);
            let mut innermost = right;
            while let Some(next) = innermost
                .field("right")
                .filter(|r| r.kind() == "assignment")
            {
                innermost = next;
            }
            if let Some(value) = innermost.field("right") {
                let flow = self.expression(&value);
                self.bind(&left, &flow, false);
            }
            return;
        }
        let flow = self.expression(&right);
        self.bind(&left, &flow, augmented);
    }
}

/// The seed of `array` before the loop: the constant index a statement writes it at, as `-1`
/// in `A[-1] = ...`, and whether the value copies another array at that index, as
/// `A[-1] = np.exp(F[-1])` does when one pass starts from the end of another.
fn seed_of(function: &Node<'_>, array: &str, before: usize) -> Option<(i64, bool)> {
    function
        .dfs()
        .filter(|node| node.kind() == "assignment" && node.range().end <= before)
        .filter_map(|assign| {
            let left = assign.field("left")?;
            if left.kind() != "subscript" || array_name(&left).as_deref() != Some(array) {
                return None;
            }
            let at = integer(&first_index(&left)?)?;
            let copies = assign.field("right").is_some_and(|right| {
                right.dfs().any(|read| {
                    read.kind() == "subscript"
                        && array_name(&read).is_some_and(|other| other != array)
                        && first_index(&read).as_ref().and_then(integer) == Some(at)
                })
            });
            Some((at, copies))
        })
        .last()
}

fn loops<'t>(at: &Node<'t>, out: &mut Vec<Node<'t>>) {
    for child in at.named_children() {
        match &*child.kind() {
            "function_definition" | "class_definition" | "decorated_definition" | "lambda" => {}
            "for_statement" => {
                out.push(child.clone());
                loops(&child, out);
            }
            _ => loops(&child, out),
        }
    }
}

/// The recursion tags of a function body, sorted and without repeats.
pub(crate) fn recursion_tags(function: &Node<'_>) -> Vec<String> {
    let Some(body) = function.field("body") else {
        return Vec::new();
    };
    let mut found = Vec::new();
    loops(&body, &mut found);
    let mut tags = BTreeSet::new();
    for statement in found {
        let Some((var, direction)) = loop_of(&statement) else {
            continue;
        };
        let Some(loop_body) = statement.field("body") else {
            continue;
        };
        let mut flow = LoopFlow {
            var: &var,
            locals: HashMap::new(),
            arrays: HashMap::new(),
            recursions: Vec::new(),
        };
        for inner in loop_body.named_children() {
            flow.statement(&inner);
        }
        for (array, carry, reduced) in flow.recursions {
            let direction = match direction {
                Direction::Forward => "forward",
                Direction::Backward => "backward",
            };
            let seed = match seed_of(function, &array, statement.range().start) {
                Some((at, true)) => format!(":seed[{at}]<-[{at}]"),
                Some((at, false)) => format!(":seed[{at}]"),
                None => String::new(),
            };
            let axes: Vec<&str> = reduced.iter().map(String::as_str).collect();
            tags.insert(format!(
                "{direction}:t{carry:+}{seed}:reduce({})",
                axes.join(",")
            ));
        }
    }
    tags.into_iter().collect()
}
