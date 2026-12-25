//! What a file does with the object that each of its names holds.
//!
//! A definition says what a name holds, and not what happens to the object afterwards. This index
//! records every read of a name with what the read does: it may write into the object, pass it to
//! other code, or give it a second name.

use std::collections::{HashMap, HashSet};

use ruff_db::files::File;
use ruff_db::parsed::ParsedModuleRef;
use ruff_python_ast::name::Name;
use ruff_python_ast::visitor::source_order::{SourceOrderVisitor, TraversalSignal};
use ruff_python_ast::{self as ast, AnyNodeRef, Expr, Stmt};
use ruff_text_size::{Ranged, TextRange, TextSize};
use xpd_models::sets;
use xpd_python::{Db, Semantics};

use crate::code;

/// What one occurrence of a name does with the object behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Reads it and keeps no reference to it.
    Read,
    /// Changes it in place. The name is the column, for a write of one column.
    Write(Option<Name>),
    /// Passes it to the call at this range, which may change it or keep it.
    Passed(TextRange),
    /// Gives it a second name.
    Aliased(Name),
    /// Keeps a reference to it in a way that this index does not follow.
    Shared,
    /// Gives the name another object.
    Bind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use {
    pub range: TextRange,
    pub effect: Effect,
    /// Whether the use stands in a lambda or a comprehension, which can run later or many times.
    pub deferred: bool,
    /// The call whose callee is the name itself.
    pub called: Option<TextRange>,
}

/// The start of the function that a name belongs to, or `None` for the module.
type Owner = Option<TextSize>;

/// Every use of every name of one file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Mutations {
    by_name: HashMap<Name, Vec<(Owner, Use)>>,
    /// The names that `global` or `nonlocal` takes from another scope.
    declared: HashSet<Name>,
}

impl Mutations {
    /// Every use of `name` in the file, in the order of the text.
    pub fn uses(&self, name: &str) -> impl Iterator<Item = &Use> {
        self.of(name).iter().map(|(_, found)| found)
    }

    /// The uses of `name` in the function that starts at `owner`.
    pub(crate) fn within(&self, owner: Owner, name: &str) -> impl Iterator<Item = &Use> {
        self.of(name)
            .iter()
            .filter(move |(own, _)| *own == owner)
            .map(|(_, found)| found)
    }

    /// Whether a function inside `body`, which is the one at `owner`, uses `name` too.
    pub(crate) fn captured(&self, owner: Owner, body: TextRange, name: &str) -> bool {
        (self.of(name).iter()).any(|(own, found)| *own != owner && body.contains_range(found.range))
    }

    pub(crate) fn is_declared(&self, name: &str) -> bool {
        self.declared.contains(name)
    }

    fn of(&self, name: &str) -> &[(Owner, Use)] {
        self.by_name.get(name).map_or(&[], Vec::as_slice)
    }
}

/// What `file` does with the objects behind its names.
#[salsa::tracked(returns(ref))]
pub fn mutations(db: &dyn Db, file: File) -> Mutations {
    let parsed: ParsedModuleRef = Semantics::of(db, file).parsed();
    let mut index = Index::default();
    index.visit_body(&parsed.syntax().body);
    index.found
}

#[derive(Default)]
struct Index<'a> {
    found: Mutations,
    around: Vec<AnyNodeRef<'a>>,
}

impl<'a> SourceOrderVisitor<'a> for Index<'a> {
    fn enter_node(&mut self, node: AnyNodeRef<'a>) -> TraversalSignal {
        match node {
            AnyNodeRef::ExprName(name) => self.record(name),
            AnyNodeRef::StmtGlobal(statement) => self.declare(&statement.names),
            AnyNodeRef::StmtNonlocal(statement) => self.declare(&statement.names),
            _ => {}
        }
        self.around.push(node);
        TraversalSignal::Traverse
    }

    fn leave_node(&mut self, _: AnyNodeRef<'a>) {
        self.around.pop();
    }
}

impl<'a> Index<'a> {
    fn declare(&mut self, names: &[ast::Identifier]) {
        (self.found.declared).extend(names.iter().map(|name| name.id.clone()));
    }

    fn record(&mut self, name: &'a ast::ExprName) {
        let mut deferred = false;
        let mut owner = None;
        for (depth, node) in self.around.iter().enumerate().rev() {
            match node {
                AnyNodeRef::ExprLambda(_)
                | AnyNodeRef::ExprListComp(_)
                | AnyNodeRef::ExprSetComp(_)
                | AnyNodeRef::ExprDictComp(_)
                | AnyNodeRef::ExprGenerator(_) => deferred = true,
                AnyNodeRef::StmtFunctionDef(function) => {
                    let in_body = self.around.get(depth + 1).is_some_and(|inner| {
                        function
                            .body
                            .first()
                            .is_some_and(|first| inner.start() >= first.start())
                    });
                    if in_body {
                        owner = Some(function.start());
                        break;
                    }
                }
                _ => {}
            }
        }
        let parent = self.around.last().copied();
        let called = match parent {
            Some(AnyNodeRef::ExprCall(call)) if call.func.range() == name.range() => {
                Some(call.range())
            }
            _ => None,
        };
        let found = Use {
            range: name.range(),
            effect: self.effect(name),
            deferred,
            called,
        };
        (self.found.by_name.entry(name.id.clone()).or_default()).push((owner, found));
    }

    /// The node `up` levels above the name being recorded.
    fn above(&self, up: usize) -> Option<AnyNodeRef<'a>> {
        self.around.iter().rev().nth(up).copied()
    }

    fn effect(&self, name: &ast::ExprName) -> Effect {
        if !name.ctx.is_load() {
            return match self.above(0) {
                Some(AnyNodeRef::StmtAugAssign(_)) => Effect::Write(None),
                _ => Effect::Bind,
            };
        }
        match self.above(0) {
            Some(AnyNodeRef::ExprAttribute(attribute)) => self.attribute_effect(attribute),
            Some(AnyNodeRef::ExprSubscript(subscript)) => {
                if subscript.value.range() != name.range() {
                    Effect::Shared
                } else if subscript.ctx.is_load() {
                    Effect::Read
                } else {
                    Effect::Write(self.written_column(&subscript.slice))
                }
            }
            Some(AnyNodeRef::Arguments(_)) => Self::argument_effect(self.above(1)),
            Some(AnyNodeRef::Keyword(_)) => Self::argument_effect(self.above(2)),
            Some(AnyNodeRef::StmtAssign(assign)) => match assign.targets.as_slice() {
                [Expr::Name(target)] => Effect::Aliased(target.id.clone()),
                _ => Effect::Shared,
            },
            Some(AnyNodeRef::StmtAnnAssign(assign)) => match &*assign.target {
                Expr::Name(target) => Effect::Aliased(target.id.clone()),
                _ => Effect::Shared,
            },
            Some(
                AnyNodeRef::StmtExpr(_) | AnyNodeRef::ExprBinOp(_) | AnyNodeRef::ExprCompare(_),
            ) => Effect::Read,
            _ => Effect::Shared,
        }
    }

    /// The column that `frame[slice] = ...` writes, unless the statement deletes it.
    fn written_column(&self, slice: &Expr) -> Option<Name> {
        let deletes = (self.around.iter()).any(|node| matches!(node, AnyNodeRef::StmtDelete(_)));
        code::string(slice).filter(|_| !deletes)
    }

    fn argument_effect(call: Option<AnyNodeRef<'a>>) -> Effect {
        let Some(AnyNodeRef::ExprCall(call)) = call else {
            return Effect::Shared;
        };
        match &*call.func {
            Expr::Name(callee)
                if sets::builtins::READING_BUILTINS.contains(&callee.id.as_str()) =>
            {
                Effect::Read
            }
            _ => Effect::Passed(call.range()),
        }
    }

    fn attribute_effect(&self, attribute: &ast::ExprAttribute) -> Effect {
        use sets::pandas::{
            DATA_ATTRIBUTES, INDEXERS, LAZY_ATTRIBUTES, LEAKING_ATTRIBUTES, RECEIVER_MUTATORS,
        };
        if !attribute.ctx.is_load() {
            return Effect::Write(None);
        }
        let name = attribute.attr.as_str();
        let own = attribute.range();
        let (mut called, mut indexed, mut continued) = (None, None, false);
        match self.above(1) {
            Some(AnyNodeRef::ExprCall(call)) if call.func.range() == own => called = Some(call),
            Some(AnyNodeRef::ExprSubscript(around)) if around.value.range() == own => {
                indexed = Some(around);
            }
            Some(AnyNodeRef::ExprAttribute(around)) => {
                if !around.ctx.is_load() {
                    return Effect::Write(None);
                }
                continued = true;
            }
            _ => {}
        }
        if let Some(around) = indexed
            && !around.ctx.is_load()
        {
            return Effect::Write(None);
        }
        if let Some(call) = called
            && (RECEIVER_MUTATORS.contains(&name) || code::passes_inplace_keyword(call))
        {
            return Effect::Write(None);
        }
        let reads = if LEAKING_ATTRIBUTES.contains(&name) {
            false
        } else if INDEXERS.contains(&name) {
            indexed.is_some()
        } else if LAZY_ATTRIBUTES.contains(&name) {
            self.materialized(own)
        } else {
            called.is_some() || indexed.is_some() || continued || DATA_ATTRIBUTES.contains(&name)
        };
        if reads { Effect::Read } else { Effect::Shared }
    }

    /// Whether the chain that starts at the attribute at `start` ends in a call that makes a new
    /// object, such as `df.groupby("k")["v"].sum()`, and not in one that refers to the table.
    fn materialized(&self, start: TextRange) -> bool {
        let mut own = start;
        let mut last = None;
        for node in self.around.iter().rev().skip(1) {
            let continues = match node {
                AnyNodeRef::ExprCall(call) => call.func.range() == own,
                AnyNodeRef::ExprAttribute(attribute) => attribute.value.range() == own,
                AnyNodeRef::ExprSubscript(subscript) => subscript.value.range() == own,
                _ => false,
            };
            if !continues {
                break;
            }
            own = node.range();
            last = Some(*node);
        }
        let Some(AnyNodeRef::ExprCall(call)) = last else {
            return false;
        };
        let Expr::Attribute(method) = &*call.func else {
            return false;
        };
        ![
            sets::pandas::LAZY_ATTRIBUTES,
            sets::pandas::LEAKING_ATTRIBUTES,
            sets::pandas::INDEXERS,
        ]
        .iter()
        .any(|names| names.contains(&method.attr.as_str()))
    }
}

/// Whether the name in `uses` may hold a changed object at `until`, when it was bound at `since`.
///
/// `loops` are the loops around the place of the question. A use in one of them counts when it
/// stands later in the text too, because it runs before the next pass.
pub(crate) fn between<'u>(
    uses: impl Iterator<Item = &'u Use>,
    since: TextSize,
    until: TextSize,
    loops: &[TextRange],
) -> impl Iterator<Item = &'u Use> {
    uses.filter(move |found| {
        let at = found.range.start();
        (since <= at && at < until) || loops.iter().any(|own| own.contains(at))
    })
}

/// The loops of the function around the place at `levels` that a value bound at `since` goes
/// round: those that start after it, and those that hold it when it stands after the place.
pub(crate) fn loops_around(
    levels: &[code::Level<'_>],
    since: TextSize,
    until: TextSize,
) -> Vec<TextRange> {
    code::within_function(levels)
        .iter()
        .filter_map(|level| level.statement())
        .filter(|statement| matches!(statement, Stmt::For(_) | Stmt::While(_)))
        .map(Ranged::range)
        .filter(|range| range.start() >= since || (since > until && range.contains(since)))
        .collect()
}
