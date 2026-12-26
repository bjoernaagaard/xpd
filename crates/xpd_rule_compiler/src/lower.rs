//! Lowers one rule object to operations.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use serde_json::{Map, Value};
use xpd_python::{field_id, kind_id};
use xpd_rule_ir::{CallId, CaptureId, Check, FieldId, MatcherOp, OpId, Stop};

use crate::compiler::{Compiler, Utilities};
use crate::pattern::{self, kind_number};
use crate::share::{Facts, number};
use crate::text::TextTest;

/// How deep utilities can call each other. A rule that needs more never ends.
const MAX_DEPTH: usize = 64;

/// What the names in a rule object refer to.
#[derive(Clone)]
pub(crate) struct Names<'a> {
    /// Tells the utilities of this object from those of others.
    pub(crate) scope: u32,
    pub(crate) local: Option<&'a Map<String, Value>>,
    pub(crate) global: &'a Utilities,
    /// The values of the arguments of the enclosing utility.
    pub(crate) arguments: Option<Rc<Arguments>>,
}

pub(crate) type Arguments = BTreeMap<String, Argument>;

/// A rule that a caller passes to a utility.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Argument {
    test: OpId,
    /// The metavariables that the rule itself names, and that the caller gets.
    exports: Vec<CaptureId>,
}

/// A utility as one scope calls it.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Utility {
    scope: u32,
    name: String,
    arguments: Vec<(String, Argument)>,
}

/// A utility that is being lowered.
pub(crate) struct OpenUtility {
    utility: Utility,
    /// Set when the utility refers to itself.
    call: Option<CallId>,
    /// The utilities that were lowered while this one was open. They can hold a call of it, which
    /// leads nowhere when this one fails.
    inner: Vec<Utility>,
    binds: bool,
}

pub(crate) fn object<'a>(value: &'a Value, what: &str) -> Result<&'a Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("`{what}` is not an object"))
}

pub(crate) fn text<'a>(value: &'a Value, what: &str) -> Result<&'a str, String> {
    value
        .as_str()
        .ok_or_else(|| format!("`{what}` is not a string"))
}

pub(crate) fn known_keys(object: &Map<String, Value>, known: &[&str]) -> Result<(), String> {
    match object.keys().find(|key| !known.contains(&key.as_str())) {
        Some(key) => Err(format!("unsupported key `{key}`")),
        None => Ok(()),
    }
}

/// `An+B` as `(A, B)`.
fn position(value: &Value) -> Result<(i32, i32), String> {
    let wrong = || format!("unsupported nthChild position {value}");
    if let Some(offset) = value.as_u64() {
        return Ok((0, i32::try_from(offset).map_err(|_| wrong())?));
    }
    let text: String = value
        .as_str()
        .ok_or_else(wrong)?
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let number = |digits: &str| digits.parse::<i32>().map_err(|_| wrong());
    let Some((step, offset)) = text.split_once(['n', 'N']) else {
        return Ok((0, number(&text)?));
    };
    let step = match step {
        "" | "+" => 1,
        "-" => -1,
        step => number(step)?,
    };
    let offset = match offset {
        "" => 0,
        offset if offset.starts_with(['+', '-']) => number(offset)?,
        _ => return Err(wrong()),
    };
    Ok((step, offset))
}

const RULE_KEYS: &[&str] = &[
    "pattern", "kind", "regex", "nthChild", "inside", "has", "precedes", "follows", "all", "any",
    "not", "matches",
];
const RELATION_KEYS: &[&str] = &[
    "pattern", "kind", "regex", "nthChild", "inside", "has", "precedes", "follows", "all", "any",
    "not", "matches", "stopBy", "field",
];

impl Compiler {
    /// The operation for the rule object `rule`. The metavariables that it names, outside the
    /// utilities that it refers to, join `named`.
    pub(crate) fn rule(
        &mut self,
        rule: &Value,
        names: &Names<'_>,
        named: &mut BTreeSet<CaptureId>,
    ) -> Result<OpId, String> {
        let rule = object(rule, "rule")?;
        known_keys(rule, RULE_KEYS)?;
        self.members(rule, names, named)
    }

    fn members(
        &mut self,
        rule: &Map<String, Value>,
        names: &Names<'_>,
        named: &mut BTreeSet<CaptureId>,
    ) -> Result<OpId, String> {
        let mut ops = Vec::new();
        if let Some(pattern) = rule.get("pattern") {
            ops.push(self.pattern(pattern, named)?);
        }
        if let Some(kind) = rule.get("kind") {
            let name = text(kind, "kind")?;
            let kind = kind_id(name).ok_or_else(|| format!("unknown kind `{name}`"))?;
            ops.push(self.shared.op(MatcherOp::Kind(kind_number(kind))));
        }
        if let Some(regex) = rule.get("regex") {
            ops.push(self.regex(text(regex, "regex")?)?);
        }
        if let Some(nth_child) = rule.get("nthChild") {
            ops.push(self.nth_child(nth_child, names, named)?);
        }
        if let Some(all) = rule.get("all") {
            let all = self.list(all, names, named)?;
            ops.push(self.shared.all(all));
        }
        if let Some(any) = rule.get("any") {
            let any = self.list(any, names, named)?;
            ops.push(self.shared.any(any));
        }
        if let Some(not) = rule.get("not") {
            let not = self.rule(not, names, named)?;
            ops.push(self.shared.op(MatcherOp::Not(not)));
        }
        match rule.get("matches") {
            Some(Value::String(name)) => ops.push(self.reference(name, names)?),
            Some(Value::Object(calls)) if !calls.is_empty() => {
                for (name, arguments) in calls {
                    ops.push(self.template(name, arguments, names, named)?);
                }
            }
            Some(_) => return Err("`matches` is neither a name nor a call".to_owned()),
            None => {}
        }
        for relation in ["inside", "has", "precedes", "follows"] {
            if let Some(test) = rule.get(relation) {
                ops.push(self.relation(relation, test, names, named)?);
            }
        }
        if ops.is_empty() {
            return Err("a rule object is empty".to_owned());
        }
        Ok(self.shared.all(ops))
    }

    fn list(
        &mut self,
        rules: &Value,
        names: &Names<'_>,
        named: &mut BTreeSet<CaptureId>,
    ) -> Result<Vec<OpId>, String> {
        let rules = rules.as_array().ok_or("`all` or `any` is not a list")?;
        rules
            .iter()
            .map(|rule| self.rule(rule, names, named))
            .collect()
    }

    fn pattern(
        &mut self,
        pattern: &Value,
        named: &mut BTreeSet<CaptureId>,
    ) -> Result<OpId, String> {
        let (source, selector) = if let Some(source) = pattern.as_str() {
            (source, None)
        } else {
            let pattern = object(pattern, "pattern")?;
            known_keys(pattern, &["context", "selector", "strictness"])?;
            if pattern
                .get("strictness")
                .is_some_and(|strictness| strictness != "smart")
            {
                return Err("unsupported pattern strictness".to_owned());
            }
            let context = pattern.get("context").ok_or("a pattern has no `context`")?;
            let selector = pattern.get("selector");
            (
                text(context, "context")?,
                selector.map(|kind| text(kind, "selector")).transpose()?,
            )
        };
        let pattern = pattern::parse(source, selector, &mut self.shared, named)?;
        let pattern = self.shared.pattern(pattern);
        Ok(self.shared.op(MatcherOp::Pattern(pattern)))
    }

    fn regex(&mut self, regex: &str) -> Result<OpId, String> {
        let op = match TextTest::of(regex)? {
            TextTest::In(texts) => MatcherOp::TextIn(self.shared.text_set(texts)),
            TextTest::Tail { names, dotted } => MatcherOp::TailIn {
                names: self.shared.text_set(names),
                dotted,
            },
            TextTest::Prefix(prefixes) => MatcherOp::PrefixIn(self.shared.prefixes(prefixes)),
            TextTest::Regex(pattern) => MatcherOp::Regex(self.shared.regex(pattern)),
        };
        Ok(self.shared.op(op))
    }

    fn nth_child(
        &mut self,
        nth_child: &Value,
        names: &Names<'_>,
        named: &mut BTreeSet<CaptureId>,
    ) -> Result<OpId, String> {
        let (at, of, from_end) = if let Some(options) = nth_child.as_object() {
            known_keys(options, &["position", "ofRule", "reverse"])?;
            let at = options.get("position").ok_or("nthChild has no position")?;
            let of = options
                .get("ofRule")
                .map(|rule| self.rule(rule, names, named))
                .transpose()?;
            let from_end = options.get("reverse").and_then(Value::as_bool);
            (at, of, from_end.unwrap_or(false))
        } else {
            (nth_child, None, false)
        };
        let (step, offset) = position(at)?;
        Ok(self.shared.op(MatcherOp::NthChild {
            step,
            offset,
            of,
            from_end,
        }))
    }

    fn relation(
        &mut self,
        relation: &str,
        test: &Value,
        names: &Names<'_>,
        named: &mut BTreeSet<CaptureId>,
    ) -> Result<OpId, String> {
        let test = object(test, relation)?;
        known_keys(test, RELATION_KEYS)?;
        let field = match test.get("field") {
            Some(field) => {
                let name = text(field, "field")?;
                let field = field_id(name).ok_or_else(|| format!("unknown field `{name}`"))?;
                Some(FieldId(field.id()))
            }
            None => None,
        };
        let (then, stop) = self.relative(test, names, named)?;
        let op = match relation {
            "inside" => MatcherOp::Inside { then, stop, field },
            "has" => MatcherOp::Has { then, stop, field },
            _ if field.is_some() => return Err(format!("`{relation}` takes no field")),
            "precedes" => MatcherOp::Precedes { then, stop },
            _ => MatcherOp::Follows { then, stop },
        };
        Ok(self.shared.op(op))
    }

    /// The test and the reach of a relation such as `follows`.
    pub(crate) fn relative(
        &mut self,
        test: &Map<String, Value>,
        names: &Names<'_>,
        named: &mut BTreeSet<CaptureId>,
    ) -> Result<(OpId, Stop), String> {
        let stop = match test.get("stopBy") {
            None => Stop::Neighbor,
            Some(stop) if stop == "neighbor" => Stop::Neighbor,
            Some(stop) if stop == "end" => Stop::End,
            Some(stop) => Stop::At(self.rule(stop, names, named)?),
        };
        Ok((self.members(test, names, named)?, stop))
    }

    /// `matches: name`.
    fn reference(&mut self, name: &str, names: &Names<'_>) -> Result<OpId, String> {
        let argument = names.arguments.as_ref().and_then(|all| all.get(name));
        if let Some(argument) = argument {
            let Argument { test, exports } = argument.clone();
            if !self.shared.facts(test).binds {
                return Ok(test);
            }
            let exports = self.shared.capture_set(exports);
            return Ok(self.shared.op(MatcherOp::Argument { test, exports }));
        }
        if let Some(body) = names.local.and_then(|local| local.get(name)) {
            let utility = Utility {
                scope: names.scope,
                name: name.to_owned(),
                arguments: Vec::new(),
            };
            let source = body.to_string();
            let binds =
                names.arguments.is_some() || source.contains('$') || source.contains("\"matches\"");
            return self.utility(utility, binds, |compiler| {
                compiler.rule(body, names, &mut BTreeSet::new())
            });
        }
        let utility = Utility {
            scope: self.global_scope(names.global),
            name: name.to_owned(),
            arguments: Vec::new(),
        };
        let document = names
            .global
            .get(name)
            .ok_or_else(|| format!("unknown utility `{name}`"))?;
        if document.get("arguments").is_some() {
            return Err(format!("the utility `{name}` needs arguments"));
        }
        self.utility(utility, false, |compiler| {
            let body = compiler.utility_body(document, names.global, None)?;
            Ok(compiler.scoped(body))
        })
    }

    /// `matches: { name: { ARGUMENT: rule } }`.
    fn template(
        &mut self,
        name: &str,
        arguments: &Value,
        names: &Names<'_>,
        named: &mut BTreeSet<CaptureId>,
    ) -> Result<OpId, String> {
        let document = names
            .global
            .get(name)
            .ok_or_else(|| format!("unknown utility `{name}`"))?;
        let parameters = document.get("arguments").and_then(Value::as_array);
        let parameters = parameters.ok_or_else(|| format!("`{name}` takes no arguments"))?;
        let given = object(arguments, name)?;
        if given.len() != parameters.len()
            || !parameters.iter().all(|parameter| {
                parameter
                    .as_str()
                    .is_some_and(|key| given.contains_key(key))
            })
        {
            return Err(format!("wrong arguments for the utility `{name}`"));
        }
        let mut arguments = Arguments::new();
        let mut exports = BTreeSet::new();
        for (parameter, rule) in given {
            let mut own = BTreeSet::new();
            let test = self.rule(rule, names, &mut own)?;
            exports.extend(own.iter().copied());
            let argument = Argument {
                test,
                exports: own.into_iter().collect(),
            };
            arguments.insert(parameter.clone(), argument);
        }
        named.extend(exports.iter().copied());
        let binds = arguments
            .values()
            .any(|argument| self.shared.facts(argument.test).binds);
        let utility = Utility {
            scope: self.global_scope(names.global),
            name: name.to_owned(),
            arguments: arguments.clone().into_iter().collect(),
        };
        self.utility(utility, binds, |compiler| {
            let arguments = Some(Rc::new(arguments));
            let body = compiler.utility_body(document, names.global, arguments)?;
            if !binds {
                return Ok(compiler.scoped(body));
            }
            let exports = compiler.shared.capture_set(exports.into_iter().collect());
            Ok(compiler.shared.op(MatcherOp::Template { body, exports }))
        })
    }

    /// Runs `body` in a scope of its own when it has metavariables.
    fn scoped(&mut self, body: OpId) -> OpId {
        if self.shared.facts(body).binds {
            self.shared.op(MatcherOp::Scope(body))
        } else {
            body
        }
    }

    fn utility_body(
        &mut self,
        document: &Value,
        global: &Utilities,
        arguments: Option<Rc<Arguments>>,
    ) -> Result<OpId, String> {
        let names = Names {
            scope: self.next_scope(),
            local: document.get("utils").and_then(Value::as_object),
            global,
            arguments,
        };
        self.document_rule(document, &names)
    }

    /// The `rule` of a document under its `constraints`.
    pub(crate) fn document_rule(
        &mut self,
        document: &Value,
        names: &Names<'_>,
    ) -> Result<OpId, String> {
        let rule = document.get("rule").ok_or("a document has no `rule`")?;
        let then = self.rule(rule, names, &mut BTreeSet::new())?;
        let Some(constraints) = document.get("constraints").filter(|all| !all.is_null()) else {
            return Ok(then);
        };
        let mut checks = Vec::new();
        for (name, rule) in object(constraints, "constraints")? {
            let test = self.rule(rule, names, &mut BTreeSet::new())?;
            let capture = self.shared.capture(name);
            checks.push(Check { capture, test });
        }
        if checks.is_empty() {
            return Ok(then);
        }
        let checks = self.shared.checks(checks);
        Ok(self.shared.op(MatcherOp::Where { then, checks }))
    }

    /// The operation of a utility, which `lower` makes the first time. `binds` says whether a
    /// call of the utility from inside itself can touch the metavariables of the caller.
    fn utility(
        &mut self,
        utility: Utility,
        binds: bool,
        lower: impl FnOnce(&mut Self) -> Result<OpId, String>,
    ) -> Result<OpId, String> {
        if let Some(known) = self.utilities.get(&utility) {
            return Ok(*known);
        }
        if let Some(open) = self.open.iter_mut().find(|open| open.utility == utility) {
            let calls = &mut self.shared.program.calls;
            let call = *open.call.get_or_insert_with(|| {
                calls.push(OpId(0));
                CallId(number(calls.len() - 1))
            });
            let facts = Facts {
                kinds: None,
                binds: open.binds,
                cost: 60,
            };
            return Ok(self.shared.push(MatcherOp::Call(call), facts, true));
        }
        if self.open.len() == MAX_DEPTH {
            return Err(format!("the utility `{}` never ends", utility.name));
        }
        self.open.push(OpenUtility {
            utility,
            call: None,
            inner: Vec::new(),
            binds,
        });
        let op = lower(self);
        let mut open = self.open.pop().expect("this call pushed a utility");
        match (&op, open.call) {
            (Ok(op), call) => {
                if let Some(call) = call {
                    self.shared.program.calls[call.index()] = *op;
                }
                self.utilities.insert(open.utility.clone(), *op);
                open.inner.push(open.utility);
            }
            (Err(_), Some(_)) => {
                for utility in open.inner.drain(..) {
                    self.utilities.remove(&utility);
                }
            }
            (Err(_), None) => {}
        }
        if let Some(around) = self.open.last_mut() {
            around.inner.extend(open.inner);
        }
        op
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{Compiled, RuleSource};

    #[test]
    fn a_utility_that_needs_an_unsupported_one_is_unsupported() {
        let inner_first = json!({"kind": "call", "has": {"matches": "B"}});
        let relaxed = json!({"pattern": {"context": "f()", "strictness": "relaxed"}});
        let utilities = Utilities::new(
            "project",
            [
                json!({"id": "A", "rule": {"any": [inner_first, relaxed]}}),
                json!({"id": "B", "rule": {"kind": "argument_list", "has": {"matches": "A"}}}),
            ],
        );
        for order in [["A", "B"], ["B", "A"]] {
            let mut compiler = Compiler::default();
            for name in order {
                let document =
                    json!({"language": "Python", "rule": {"kind": "call", "matches": name}});
                let compiled = compiler.add(RuleSource {
                    pack: "p",
                    rule: name,
                    position: 0,
                    document: &document,
                    utilities: &utilities,
                });
                assert!(
                    matches!(compiled, Compiled::Unsupported(_)),
                    "{name} in {order:?}: {compiled:?}"
                );
            }
        }
    }

    #[test]
    fn positions_read_as_in_css() {
        for (value, parsed) in [
            (json!(2), (0, 2)),
            (json!("3"), (0, 3)),
            (json!("2n + 1"), (2, 1)),
            (json!("-n+3"), (-1, 3)),
            (json!("n"), (1, 0)),
            (json!("+N-2"), (1, -2)),
        ] {
            assert_eq!(position(&value), Ok(parsed), "{value}");
        }
        for value in [
            json!("odd"),
            json!("2n3"),
            json!(""),
            json!(-1),
            json!("n+"),
        ] {
            assert!(position(&value).is_err(), "{value}");
        }
    }
}
