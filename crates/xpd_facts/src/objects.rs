//! The names that hold one object, and what the code does with it through each of them.

use ruff_python_ast::name::Name;
use ruff_python_ast::{self as ast, Expr};
use ruff_text_size::{Ranged, TextRange, TextSize};
use xpd_python::{Definition, Source};

use crate::code::Nesting;
use crate::eval::Eval;
use crate::uses::{Effect, Use, loops_around, mutations, uses_between};

/// The object behind a read of `name`, which got it from one of `definitions`.
#[derive(Clone, Copy)]
pub(crate) struct Object<'a, 'db> {
    pub(crate) name: &'a Name,
    pub(crate) definitions: &'a [Definition<'db>],
    /// The statements around the read.
    pub(crate) levels: &'a [Nesting<'a>],
}

/// How a name got the object.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Binding<'db> {
    Definition(Definition<'db>),
    /// By an assignment of the name at this range.
    Copy(TextRange),
}

/// The names whose object the value of `expr` can be.
fn passed_on(expr: &Expr) -> Vec<&ast::ExprName> {
    match expr {
        Expr::Name(name) => vec![name],
        Expr::Named(named) => passed_on(&named.value),
        Expr::If(choice) => [&choice.body, &choice.orelse]
            .into_iter()
            .flat_map(|value| passed_on(value))
            .collect(),
        Expr::BoolOp(operation) => operation.values.iter().flat_map(passed_on).collect(),
        _ => Vec::new(),
    }
}

impl<'db> Eval<'db> {
    /// The names that `definition` takes its object from.
    fn copied_from(&self, definition: Definition<'db>) -> Vec<&ast::ExprName> {
        match self.source(definition) {
            Source::Assigned { value, .. } => passed_on(value),
            Source::Element {
                value: Expr::Tuple(tuple),
                slot,
            } => tuple.elts.get(slot).map_or_else(Vec::new, passed_on),
            _ => Vec::new(),
        }
    }

    fn is_bound_by(&self, definition: Definition<'db>, binding: Binding<'db>) -> bool {
        match binding {
            Binding::Definition(own) => own == definition,
            Binding::Copy(range) => {
                (self.copied_from(definition).iter()).any(|name| name.range() == range)
            }
        }
    }

    fn names_object(&self, found: &Use, binding: Binding<'db>) -> bool {
        let Some(Expr::Name(name)) = self.expression_at(found.range) else {
            return true;
        };
        (self.sem.before(name).definitions.into_iter())
            .any(|definition| self.is_bound_by(definition, binding))
    }

    /// The names that already held the object when `object` got it, and `object` itself.
    fn sources(&self, object: Object<'_, 'db>) -> Vec<(Name, Binding<'db>)> {
        let mut found = Vec::new();
        let mut open: Vec<_> = (object.definitions.iter())
            .map(|definition| (object.name.clone(), *definition))
            .collect();
        while let Some((name, definition)) = open.pop() {
            let entry = (name, Binding::Definition(definition));
            if found.contains(&entry) {
                continue;
            }
            found.push(entry);
            for name in self.copied_from(definition) {
                let reaching = self.sem.before(name);
                if !reaching.outside_function {
                    open.extend((reaching.definitions.iter()).map(|own| (name.id.clone(), *own)));
                }
            }
        }
        found
    }

    /// What the code between `since` and `until` does with the object, through all of its names.
    /// A nested function can run at any time, so its uses always count.
    pub(crate) fn uses_of(
        &self,
        object: Object<'_, 'db>,
        since: TextSize,
        until: TextSize,
    ) -> Vec<&'db Use> {
        let index = mutations(self.db, self.file);
        let owner = Self::owner(object.levels);
        let body = Self::body(object.levels);
        let loops = loops_around(object.levels, since, until);
        let mut names = self.sources(object);
        let mut uses: Vec<&Use> = Vec::new();
        let mut next = 0;
        while let Some((name, binding)) = names.get(next).cloned() {
            next += 1;
            for found in index.within(owner, &name) {
                if let Effect::Aliased(targets) = &found.effect
                    && self.names_object(found, binding)
                {
                    for target in targets {
                        let entry = (target.clone(), Binding::Copy(found.range));
                        if !names.contains(&entry) {
                            names.push(entry);
                        }
                    }
                }
            }
            let is_change = |found: &&Use| !matches!(found.effect, Effect::Read | Effect::Bind);
            uses.extend(
                uses_between(index.within(owner, &name), since, until, &loops)
                    .filter(is_change)
                    .filter(|found| !matches!(found.effect, Effect::Aliased(_)))
                    .filter(|found| self.names_object(found, binding)),
            );
            uses.extend(
                (index.nested(owner, body, &name))
                    .filter(is_change)
                    .filter(|found| self.captures(found, |own| self.is_bound_by(own, binding))),
            );
        }
        uses.sort_by_key(|found| found.range.start());
        uses.dedup_by_key(|found| found.range);
        uses
    }

    pub(crate) fn any_use(
        &self,
        object: Object<'_, 'db>,
        since: TextSize,
        until: TextSize,
        matches: impl Fn(&Use) -> bool,
    ) -> bool {
        self.uses_of(object, since, until).into_iter().any(matches)
    }
}
