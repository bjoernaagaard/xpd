//! Reads the fact of an expression from its parts.
//!
//! The functions here follow no name themselves. They ask [`definition_fact`] for what a name
//! holds, so every step that can repeat is a query and nothing needs a depth limit.

use std::cell::Cell;

use ruff_db::files::File;
use ruff_db::parsed::ParsedModuleRef;
use ruff_db::source::source_text;
use ruff_python_ast::name::Name;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{self as ast, Expr, Stmt};
use ruff_text_size::{Ranged, TextRange, TextSize};
use xpd_models::{Dtype, Library, Returns};
use xpd_python::{Db, Definition, Reaching, Resolution, Semantics, Source};

use crate::code::{self, Level};
use crate::lattice::{ArrayFact, DomainFact, EstimatorFact, TableFact};
use crate::queries::{
    Evidence, Export, Exported, Reach, class_kind, definition_fact, exported_fact, return_fact,
};
use crate::uses::{Effect, between, loops_around, mutations};

/// What the callee of a call is.
pub(crate) enum Callee<'db> {
    /// A function or a class of this file.
    Local(Definition<'db>),
    /// What another file of the project exports.
    Project(Exported),
    /// The dotted path of anything else that an import names.
    Library(String),
    Builtin,
    /// Not a name that an import, a `def` or a `class` binds, such as a method of a value.
    Value,
}

/// Reads facts from one file.
pub(crate) struct Eval<'db> {
    pub(crate) db: &'db dyn Db,
    pub(crate) file: File,
    pub(crate) sem: Semantics<'db>,
    pub(crate) parsed: ParsedModuleRef,
    reach: Cell<Reach>,
}

impl<'db> Eval<'db> {
    pub(crate) fn new(db: &'db dyn Db, file: File) -> Self {
        let sem = Semantics::of(db, file);
        let parsed = sem.parsed();
        Self {
            db,
            file,
            sem,
            parsed,
            reach: Cell::new(Reach::Statements),
        }
    }

    pub(crate) fn evidence(&self, fact: DomainFact) -> Evidence {
        Evidence {
            fact,
            reach: self.reach.get(),
        }
    }

    /// The farthest that an answer so far was looked for.
    pub(crate) fn reach(&self) -> Reach {
        self.reach.get()
    }

    fn widen(&self, reach: Reach) {
        self.reach.set(self.reach.get().max(reach));
    }

    /// What a call of the function `definition` returns.
    fn returned(&self, definition: Definition<'db>, slot: Option<usize>) -> DomainFact {
        self.widen(Reach::Functions);
        self.take(return_fact(self.db, definition, slot))
    }

    pub(crate) fn source(&self, definition: Definition<'db>) -> Source<'_> {
        self.sem.source(definition, &self.parsed)
    }

    fn take(&self, evidence: &Evidence) -> DomainFact {
        self.widen(evidence.reach);
        evidence.fact.clone()
    }

    pub(crate) fn module(&self) -> &[Stmt] {
        &self.parsed.syntax().body
    }

    pub(crate) fn levels(&self, at: TextSize) -> Vec<Level<'_>> {
        code::levels(self.module(), at)
    }

    /// The outermost expression at `range`, which may include parentheses around it.
    pub(crate) fn expression_at(&self, range: TextRange) -> Option<&Expr> {
        struct Finder<'a> {
            range: TextRange,
            found: Option<&'a Expr>,
        }
        impl<'a> Visitor<'a> for Finder<'a> {
            fn visit_stmt(&mut self, statement: &'a Stmt) {
                if self.found.is_none() && statement.range().contains_range(self.range) {
                    walk_stmt(self, statement);
                }
            }

            fn visit_expr(&mut self, expr: &'a Expr) {
                if self.found.is_some() {
                    return;
                }
                if self.range.contains_range(expr.range()) {
                    self.found = Some(expr);
                } else if expr.range().contains_range(self.range) {
                    walk_expr(self, expr);
                }
            }
        }
        let mut finder = Finder { range, found: None };
        finder.visit_body(self.module());
        let found = finder.found?;
        let text = source_text(self.db, self.file);
        let wraps = |range: TextRange| {
            (text.as_str()[range].chars())
                .all(|sign| sign.is_whitespace() || matches!(sign, '(' | ')'))
        };
        let before = TextRange::new(range.start(), found.start());
        let after = TextRange::new(found.end(), range.end());
        (wraps(before) && wraps(after)).then_some(found)
    }

    /// The name and the definition of the import alias whose name is at `range`.
    pub(crate) fn alias_at(&self, range: TextRange) -> Option<(Name, Definition<'db>)> {
        struct Finder<'a> {
            range: TextRange,
            found: Option<&'a ast::Alias>,
        }
        impl<'a> Visitor<'a> for Finder<'a> {
            fn visit_stmt(&mut self, statement: &'a Stmt) {
                if self.found.is_none() && statement.range().contains_range(self.range) {
                    walk_stmt(self, statement);
                }
            }

            fn visit_alias(&mut self, alias: &'a ast::Alias) {
                if alias.range().contains_range(self.range) {
                    self.found = Some(alias);
                }
            }
        }
        let mut finder = Finder { range, found: None };
        finder.visit_body(self.module());
        let alias = finder.found?;
        let name = alias.asname.as_ref().unwrap_or(&alias.name);
        Some((name.id.clone(), self.sem.alias_definition(alias)?))
    }

    /// What the name that `definition` binds holds right after it.
    pub(crate) fn defined(&self, definition: Definition<'db>) -> DomainFact {
        match self.source(definition) {
            Source::Assigned { value, annotation } => {
                let hint = annotation.map_or(DomainFact::Unknown, |hint| self.annotated(hint));
                match (hint, self.fact(value)) {
                    (DomainFact::Array(hint), DomainFact::Array(own)) => hint.and(own).into(),
                    (DomainFact::Table(hint), DomainFact::Table(own))
                        if own.shape.is_none() || own.shape == hint.shape =>
                    {
                        TableFact {
                            shape: hint.shape,
                            library: hint.library,
                            ..(*own).clone()
                        }
                        .into()
                    }
                    (DomainFact::Unknown, own) => own,
                    (hint, _) => hint,
                }
            }
            Source::Element { value, slot } => self.element(value, slot),
            Source::Parameter {
                function,
                parameter,
                position,
                variadic: false,
            } => match &parameter.annotation {
                Some(hint) => self.annotated(hint),
                None if position == Some(0) => self
                    .class_of_method(function)
                    .filter(|_| function.decorator_list.is_empty())
                    .map_or(DomainFact::Unknown, |class| {
                        class_kind(self.db, class).instance()
                    }),
                None => DomainFact::Unknown,
            },
            Source::Import => self
                .imported(definition)
                .map_or(DomainFact::Unknown, |found| found.value),
            Source::Parameter { .. }
            | Source::Function(_)
            | Source::Class(_)
            | Source::TypeAlias(_)
            | Source::Other => DomainFact::Unknown,
        }
    }

    /// The class whose body holds the statement `function`.
    pub(crate) fn class_of_method(
        &self,
        function: &ast::StmtFunctionDef,
    ) -> Option<Definition<'db>> {
        let levels = self.levels(function.start());
        let [.., class, own] = levels.as_slice() else {
            return None;
        };
        let (Some(Stmt::ClassDef(class)), Some(own)) = (class.statement(), own.statement()) else {
            return None;
        };
        (own.range() == function.range())
            .then(|| self.sem.class_definition(class))
            .flatten()
    }

    /// What the import `definition` binds, when the project itself defines it.
    pub(crate) fn imported(&self, definition: Definition<'db>) -> Option<Exported> {
        self.project_export(self.sem.defined_name(definition)?.as_str())
    }

    /// What the dotted path `path` names, when the project itself defines it.
    pub(crate) fn project_export(&self, path: &str) -> Option<Exported> {
        if is_modelled(path) {
            return None;
        }
        let (file, name) = self.sem.first_party(path)?;
        self.widen(Reach::Files);
        Some(exported_fact(self.db, Export::new(self.db, file, Name::new(name))).clone())
    }

    pub(crate) fn callee(&self, callee: &Expr) -> Callee<'db> {
        if let Expr::Name(name) = callee {
            let reaching = self.sem.reaching(name);
            if reaching.definitions.is_empty() {
                return Callee::Builtin;
            }
            if let [definition] = reaching.definitions.as_slice()
                && matches!(
                    self.source(*definition),
                    Source::Function(_) | Source::Class(_)
                )
            {
                return Callee::Local(*definition);
            }
        }
        match self.sem.qualified_name(callee) {
            Resolution::Known(path) => match self.project_export(path.as_str()) {
                Some(found) => Callee::Project(found),
                None => Callee::Library(path.as_str().to_owned()),
            },
            Resolution::Ambiguous(_) | Resolution::Unknown => Callee::Value,
        }
    }

    pub(crate) fn fact(&self, expr: &Expr) -> DomainFact {
        match expr {
            Expr::Name(name) => self.name(name),
            Expr::Named(named) => self.fact(&named.value),
            Expr::Call(call) => self.call(call),
            Expr::Attribute(attribute) => self.attribute(attribute),
            Expr::Subscript(subscript) => self.subscript(subscript),
            Expr::If(choice) => self.fact(&choice.body).join(self.fact(&choice.orelse)),
            Expr::BoolOp(operation) => (operation.values.iter())
                .fold(DomainFact::Bottom, |fact, value| {
                    fact.join(self.fact(value))
                }),
            Expr::Compare(comparison) => {
                let array = comparison
                    .operands
                    .iter()
                    .any(|part| self.fact(part).array().array);
                ArrayFact {
                    array,
                    dtype: Some(Dtype::Bool),
                    finite: true,
                    ..ArrayFact::default()
                }
                .into()
            }
            Expr::UnaryOp(operation) => self.unary(operation),
            Expr::BinOp(operation) => self.binary(operation),
            Expr::BooleanLiteral(_) => ArrayFact::scalar(Dtype::Bool, true).into(),
            Expr::NumberLiteral(number) => match number.value {
                ast::Number::Int(_) => ArrayFact::scalar(Dtype::Int, true).into(),
                ast::Number::Float(_) => ArrayFact::scalar(Dtype::Float64, true).into(),
                ast::Number::Complex { .. } => DomainFact::Other,
            },
            Expr::List(_) | Expr::Tuple(_) | Expr::ListComp(_) => ArrayFact::sequence().into(),
            Expr::Dict(_)
            | Expr::Set(_)
            | Expr::DictComp(_)
            | Expr::SetComp(_)
            | Expr::Generator(_)
            | Expr::Lambda(_)
            | Expr::StringLiteral(_)
            | Expr::BytesLiteral(_)
            | Expr::FString(_)
            | Expr::TString(_)
            | Expr::NoneLiteral(_) => DomainFact::Other,
            Expr::Await(_)
            | Expr::Yield(_)
            | Expr::YieldFrom(_)
            | Expr::EllipsisLiteral(_)
            | Expr::Starred(_)
            | Expr::Slice(_)
            | Expr::IpyEscapeCommand(_) => DomainFact::Unknown,
        }
    }

    /// What `name` holds right before its statement runs, from every definition that reaches it.
    fn name(&self, name: &ast::ExprName) -> DomainFact {
        let reaching = self.sem.before(name);
        if reaching.definitions.is_empty() || reaching.may_be_unbound {
            return DomainFact::Unknown;
        }
        let levels = self.levels(name.start());
        let until =
            (levels.last().and_then(|level| level.statement())).map_or(name.start(), Ranged::start);
        let mut fact = DomainFact::Bottom;
        for definition in &reaching.definitions {
            let held = self.take(definition_fact(self.db, *definition));
            fact = fact.join(if reaching.outside_function {
                match self.source(*definition) {
                    Source::Import => held.after_unseen_code(),
                    _ => DomainFact::Unknown,
                }
            } else {
                self.after_uses(held, &name.id, self.bound_at(*definition), until, &levels)
            });
        }
        let since = self.bound_by(&reaching);
        self.after_guards(fact, &name.id, since, until, &levels)
    }

    /// Where the statement or the parameter of `definition` ends.
    pub(crate) fn bound_at(&self, definition: Definition<'db>) -> TextSize {
        definition.full_range(self.db, &self.parsed).range().end()
    }

    /// Where the last of `reaching` in the text ends.
    pub(crate) fn bound_by(&self, reaching: &Reaching<'db>) -> TextSize {
        (reaching.definitions.iter())
            .map(|definition| self.bound_at(*definition))
            .max()
            .unwrap_or_default()
    }

    /// The function around the place at `levels`, as [`mutations`] names it.
    pub(crate) fn owner(levels: &[Level<'_>]) -> Option<TextSize> {
        let inner = code::within_function(levels).len();
        let function = levels.len().checked_sub(inner + 1)?;
        levels[function].statement().map(Ranged::start)
    }

    /// `fact` of `name` after what the code between `since` and `until` does with the object.
    fn after_uses(
        &self,
        fact: DomainFact,
        name: &Name,
        since: TextSize,
        until: TextSize,
        levels: &[Level<'_>],
    ) -> DomainFact {
        if !matches!(fact, DomainFact::Table(_) | DomainFact::Array(_)) {
            return fact;
        }
        let index = mutations(self.db, self.file);
        let owner = Self::owner(levels);
        let loops = loops_around(levels, since, until);
        let mut fact = fact;
        for found in between(index.within(owner, name), since, until, &loops) {
            fact = match &found.effect {
                Effect::Read | Effect::Shared | Effect::Bind => fact,
                Effect::Write(column) => fact.after_write(column.clone()),
                Effect::Passed(call) => {
                    if self.call_may_change(*call, found.range) {
                        fact.after_pass()
                    } else {
                        fact
                    }
                }
                Effect::Aliased(other) => {
                    if other != name
                        && self.alias_changes(owner, other, found.range.end(), until, &loops)
                    {
                        fact.after_write(None)
                    } else {
                        fact
                    }
                }
            };
        }
        fact
    }

    /// Whether code between `since` and `until` changes an object through its second name `alias`.
    fn alias_changes(
        &self,
        owner: Option<TextSize>,
        alias: &str,
        since: TextSize,
        until: TextSize,
        loops: &[TextRange],
    ) -> bool {
        let index = mutations(self.db, self.file);
        let mut open = vec![Name::new(alias)];
        let mut followed = Vec::new();
        while let Some(alias) = open.pop() {
            for found in between(index.within(owner, &alias), since, until, loops) {
                match &found.effect {
                    Effect::Write(_) => return true,
                    Effect::Passed(call) if self.call_may_change(*call, found.range) => {
                        return true;
                    }
                    Effect::Aliased(next) if !followed.contains(next) => open.push(next.clone()),
                    _ => {}
                }
            }
            followed.push(alias);
        }
        false
    }

    /// Whether the object that `name` was bound to at `since` may have changed at `until`.
    pub(crate) fn changed(
        &self,
        name: &Name,
        since: TextSize,
        until: TextSize,
        levels: &[Level<'_>],
    ) -> bool {
        let loops = loops_around(levels, since, until);
        self.alias_changes(Self::owner(levels), name, since, until, &loops)
    }

    /// What a call evaluates to.
    fn call(&self, call: &ast::ExprCall) -> DomainFact {
        match self.callee(&call.func) {
            Callee::Local(definition) => match self.source(definition) {
                Source::Class(_) => class_kind(self.db, definition).instance(),
                _ => self.returned(definition, None),
            },
            Callee::Project(found) => found.called,
            Callee::Library(path) => self.library_call(&path, call),
            Callee::Builtin => self.builtin_call(call),
            Callee::Value => self.method(call),
        }
    }

    fn library_call(&self, path: &str, call: &ast::ExprCall) -> DomainFact {
        if let Some(class) = xpd_models::class(path) {
            return match DomainFact::of_shape(class.library, class.shape) {
                DomainFact::Estimator(_) => DomainFact::Estimator(EstimatorFact {
                    class: Some(class.name),
                }),
                fact => Self::constructed(fact, call),
            };
        }
        if let Some(function) = xpd_models::function(path) {
            if code::passes(call, function.unless) {
                return DomainFact::Unknown;
            }
            let fact = match function.returns {
                Returns::Shape(shape) => DomainFact::of_shape(function.library, shape),
                Returns::Concat => self.concat(call),
                Returns::Receiver | Returns::Reset | Returns::Levels => DomainFact::Unknown,
            };
            return self.joined(fact, call);
        }
        if let Some(transfer) = xpd_models::array_function(path, None) {
            return self.transfer(transfer, call, None).into();
        }
        DomainFact::Unknown
    }

    /// What `receiver.method(...)` evaluates to.
    fn method(&self, call: &ast::ExprCall) -> DomainFact {
        let Expr::Attribute(function) = &*call.func else {
            return DomainFact::Unknown;
        };
        let method = function.attr.as_str();
        let receiver = self.fact(&function.value);
        match &receiver {
            DomainFact::Bottom => return DomainFact::Bottom,
            DomainFact::Table(_) => return self.table_method(&receiver, method, call),
            DomainFact::Estimator(_) => {
                return own_method(
                    &receiver,
                    Library::Sklearn,
                    xpd_models::Shape::Estimator,
                    method,
                );
            }
            DomainFact::Figure => {
                return own_method(
                    &receiver,
                    Library::Plotly,
                    xpd_models::Shape::Figure,
                    method,
                );
            }
            DomainFact::Array(_) | DomainFact::Other | DomainFact::Unknown => {}
        }
        if let Some(definition) = self.own_method(&function.value, method) {
            let known = self.returned(definition, None);
            if known != DomainFact::Unknown {
                return known;
            }
        }
        if receiver == DomainFact::Other {
            return DomainFact::Unknown;
        }
        let array = (xpd_models::array_method(method)).map_or(ArrayFact::default(), |transfer| {
            self.transfer(transfer, call, Some(receiver.array()))
        });
        if array != ArrayFact::default() || receiver.array().array {
            return array.into();
        }
        self.table_method(&receiver, method, call)
    }

    /// The method `name` of the class of this file that `receiver` is an instance of.
    pub(crate) fn own_method(&self, receiver: &Expr, name: &str) -> Option<Definition<'db>> {
        let class = self.class_of_value(receiver)?;
        let Source::Class(class) = self.source(class) else {
            return None;
        };
        class.body.iter().find_map(|statement| match statement {
            Stmt::FunctionDef(function) if function.name.id == name => {
                self.sem.function_definition(function)
            }
            _ => None,
        })
    }

    /// The class of this file that the name `value` holds an instance of, by its annotation, by
    /// the call that made it, or because it is the `self` of a method.
    fn class_of_value(&self, value: &Expr) -> Option<Definition<'db>> {
        let reaching = self.sem.before(value.as_name_expr()?);
        let [definition] = reaching.definitions.as_slice() else {
            return None;
        };
        let class_at = |expr: &Expr| {
            let reaching = self.sem.reaching(expr.as_name_expr()?);
            let [class] = reaching.definitions.as_slice() else {
                return None;
            };
            matches!(self.source(*class), Source::Class(_)).then_some(*class)
        };
        match self.source(*definition) {
            Source::Assigned {
                annotation: Some(hint),
                ..
            } => class_at(hint),
            Source::Assigned {
                value: Expr::Call(call),
                ..
            } => class_at(&call.func),
            Source::Parameter {
                function,
                parameter,
                position,
                ..
            } => match &parameter.annotation {
                Some(hint) => class_at(hint),
                None if position == Some(0) => self.class_of_method(function),
                None => None,
            },
            _ => None,
        }
    }

    fn attribute(&self, attribute: &ast::ExprAttribute) -> DomainFact {
        let name = attribute.attr.as_str();
        if matches!(name, "size" | "ndim") {
            return ArrayFact::scalar(Dtype::Int, true).into();
        }
        let object = self.fact(&attribute.value);
        match &object {
            DomainFact::Bottom => return DomainFact::Bottom,
            DomainFact::Table(table) => return Self::table_attribute(table, name),
            DomainFact::Array(array) if array.array && name == "T" => return object,
            _ => {}
        }
        if let Some(class) = self.class_of_value(&attribute.value)
            && let Source::Class(class) = self.source(class)
            && let Some(hint) = class.body.iter().find_map(|statement| match statement {
                Stmt::AnnAssign(field) if code::is_name(&field.target, name) => {
                    Some(&*field.annotation)
                }
                _ => None,
            })
        {
            return self.annotated(hint);
        }
        match self.sem.qualified_name(&Expr::Attribute(attribute.clone())) {
            Resolution::Known(path) => (self.project_export(path.as_str()))
                .map_or(DomainFact::Unknown, |found| found.value),
            Resolution::Ambiguous(_) | Resolution::Unknown => DomainFact::Unknown,
        }
    }

    fn subscript(&self, subscript: &ast::ExprSubscript) -> DomainFact {
        if let Expr::Attribute(attribute) = &*subscript.value
            && attribute.attr.as_str() == "shape"
        {
            return ArrayFact::scalar(Dtype::Int, true).into();
        }
        if let Some(fact) = self.selection(subscript) {
            return fact;
        }
        match self.fact(&subscript.value) {
            DomainFact::Bottom => DomainFact::Bottom,
            DomainFact::Array(array) => self.array_element(array, &subscript.slice).into(),
            _ => DomainFact::Unknown,
        }
    }

    /// What a call of `function` returns, from its `return` statements, or from its annotation
    /// when they say nothing.
    pub(crate) fn function_result(
        &self,
        function: &ast::StmtFunctionDef,
        slot: Option<usize>,
    ) -> DomainFact {
        let body = code::returned(function).map_or(DomainFact::Unknown, |values| {
            values.into_iter().fold(DomainFact::Bottom, |fact, value| {
                fact.join(match (slot, value) {
                    (None, value) => self.fact(value),
                    (Some(slot), Expr::Tuple(tuple)) => (tuple.elts.get(slot))
                        .map_or(DomainFact::Unknown, |element| self.fact(element)),
                    (Some(_), _) => DomainFact::Unknown,
                })
            })
        });
        match (&function.returns, body) {
            (Some(hint), DomainFact::Unknown) if slot.is_none() && !function.is_async => {
                self.annotated(hint)
            }
            (_, body) => body,
        }
    }

    /// What the place `slot` of the tuple `value` holds.
    fn element(&self, value: &Expr, slot: usize) -> DomainFact {
        match value {
            Expr::Tuple(tuple) => {
                (tuple.elts.get(slot)).map_or(DomainFact::Unknown, |element| self.fact(element))
            }
            Expr::Call(call) => match self.callee(&call.func) {
                Callee::Local(definition) => self.returned(definition, Some(slot)),
                Callee::Library(path) => u8::try_from(slot)
                    .ok()
                    .and_then(|slot| xpd_models::array_function(&path, Some(slot)))
                    .map_or(DomainFact::Unknown, |transfer| {
                        self.transfer(transfer, call, None).into()
                    }),
                Callee::Value => match &*call.func {
                    Expr::Attribute(function) => self
                        .own_method(&function.value, function.attr.as_str())
                        .map_or(DomainFact::Unknown, |definition| {
                            self.returned(definition, Some(slot))
                        }),
                    _ => DomainFact::Unknown,
                },
                Callee::Project(_) | Callee::Builtin => DomainFact::Unknown,
            },
            _ => DomainFact::Unknown,
        }
    }

    /// The value of a type hint. An alias is followed to the type that it names.
    pub(crate) fn annotated(&self, hint: &Expr) -> DomainFact {
        if let Expr::Subscript(subscript) = hint {
            return Self::generic(subscript).into();
        }
        if let Expr::Name(name) = hint {
            let reaching = self.sem.reaching(name);
            if let [definition] = reaching.definitions.as_slice()
                && matches!(
                    self.source(*definition),
                    Source::TypeAlias(_) | Source::Assigned { .. }
                )
            {
                return self.take(alias_fact(self.db, *definition));
            }
        }
        self.class_named(hint).instance()
    }

    /// Follows the operand of an arithmetic operation, a comparison or an index.
    pub(crate) fn array_of(&self, expr: &Expr) -> ArrayFact {
        self.fact(expr).array()
    }
}

/// What a value has when `definition` is its type hint.
#[salsa::tracked(
    returns(ref),
    cycle_initial = |_, _, _, _| Evidence { fact: DomainFact::Unknown, reach: Reach::Statements }
)]
fn alias_fact<'db>(db: &'db dyn Db, definition: Definition<'db>) -> Evidence {
    let eval = Eval::new(db, definition.file(db));
    let fact = match eval.source(definition) {
        Source::TypeAlias(alias) => eval.annotated(&alias.value),
        Source::Assigned { value, .. } => eval.annotated(value),
        _ => DomainFact::Unknown,
    };
    eval.evidence(fact)
}

/// Whether `models/` describes the library that holds the dotted path `path`.
pub fn is_modelled(path: &str) -> bool {
    let root = path.split('.').next().unwrap_or(path);
    matches!(
        root,
        "numpy" | "pandas" | "plotly" | "polars" | "scipy" | "sklearn"
    )
}

/// What a method of an estimator or a figure returns.
fn own_method(
    receiver: &DomainFact,
    library: Library,
    shape: xpd_models::Shape,
    method: &str,
) -> DomainFact {
    match xpd_models::method(library, shape, method).map(|member| member.returns) {
        Some(Returns::Receiver) => receiver.clone(),
        Some(Returns::Shape(shape)) => DomainFact::of_shape(library, shape),
        _ => DomainFact::Unknown,
    }
}
