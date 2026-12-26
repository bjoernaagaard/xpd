//! The class of a value, and the methods and fields that the class gives it.

use ruff_python_ast::name::Name;
use ruff_python_ast::{self as ast, Expr, Stmt};
use xpd_python::{Db, Definition, Resolution, Source};

use crate::code;
use crate::eval::Eval;
use crate::lattice::DomainFact;
use crate::queries::{Evidence, Export, Reach};

/// A definition, with the code that was read to find it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, salsa::SalsaValue)]
struct Located<'db> {
    definition: Option<Definition<'db>>,
    reach: Reach,
}

impl Located<'_> {
    const NOWHERE: Self = Self {
        definition: None,
        reach: Reach::FILE,
    };
}

/// What a class says about one of its methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq, salsa::SalsaValue)]
enum Found<'db> {
    /// The body of the class defines it.
    Own(Definition<'db>),
    Inherited(Definition<'db>),
    /// Neither the class nor a class above it has the name.
    Absent,
    /// Code that was not read, or a value that is no `def`, can decide.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, salsa::SalsaValue)]
struct LocatedMethod<'db> {
    found: Found<'db>,
    reach: Reach,
}

impl LocatedMethod<'_> {
    const UNKNOWN: Self = Self {
        found: Found::Unknown,
        reach: Reach::FILE,
    };
}

/// Whether `base` is a class of the standard library that gives its subclasses no method.
fn adds_no_method(base: &Expr) -> bool {
    let base = match base {
        Expr::Subscript(generic) => &*generic.value,
        base => base,
    };
    let name = match base {
        Expr::Name(name) => name.id.as_str(),
        Expr::Attribute(attribute) => attribute.attr.as_str(),
        _ => return false,
    };
    matches!(name, "object" | "ABC" | "Generic" | "Protocol")
}

/// A name in the body of a class.
#[salsa::interned(debug)]
struct Member<'db> {
    class: Definition<'db>,
    #[returns(ref)]
    name: Name,
}

/// The class or function that `export` is, in the file that defines it.
#[salsa::tracked(returns(copy), cycle_result = |_, _, _| Located::NOWHERE)]
fn exported_definition<'db>(db: &'db dyn Db, export: Export<'db>) -> Located<'db> {
    let eval = Eval::new(db, *export.file(db));
    let reaching = eval.sem.exported(export.name(db));
    let found = match reaching.definitions.as_slice() {
        [definition] if !reaching.may_be_unbound => eval.follow_import(*definition),
        _ => None,
    };
    eval.located(found)
}

/// The class of the object that `definition` gives its name.
#[salsa::tracked(returns(copy), cycle_result = |_, _, _| Located::NOWHERE)]
fn class_of_definition<'db>(db: &'db dyn Db, definition: Definition<'db>) -> Located<'db> {
    let eval = Eval::new(db, definition.file(db));
    let class = match eval.source(definition) {
        Source::Assigned {
            annotation: Some(hint),
            ..
        } => eval.class_at(hint),
        Source::Assigned { value, .. } => eval.class_of_value(value),
        Source::Parameter {
            function,
            parameter,
            position,
            variadic: false,
        } => match &parameter.annotation {
            Some(hint) => eval.class_at(hint),
            None if position == Some(0) => eval.class_of_receiver(function),
            None => None,
        },
        _ => None,
    };
    eval.located(class)
}

/// The class of what a call of the function `definition` returns.
#[salsa::tracked(returns(copy), cycle_result = |_, _, _| Located::NOWHERE)]
fn class_of_result<'db>(db: &'db dyn Db, definition: Definition<'db>) -> Located<'db> {
    let eval = Eval::new(db, definition.file(db));
    let class = match eval.source(definition) {
        Source::Function(function) if function.decorator_list.is_empty() => {
            eval.class_returned(function)
        }
        _ => None,
    };
    eval.located(class)
}

/// Whether the method `definition` returns the object that it is called on.
#[salsa::tracked(returns(copy))]
fn returns_receiver<'db>(db: &'db dyn Db, definition: Definition<'db>) -> bool {
    let eval = Eval::new(db, definition.file(db));
    let Source::Function(function) = eval.source(definition) else {
        return false;
    };
    if eval.class_of_receiver(function).is_none() {
        return false;
    }
    let is_receiver = |value: &Expr| {
        let Expr::Name(name) = value else {
            return false;
        };
        let reaching = eval.sem.before(name);
        matches!(reaching.definitions.as_slice(), [own]
            if matches!(eval.source(*own), Source::Parameter { position: Some(0), .. }))
    };
    code::returned(function).is_some_and(|values| values.into_iter().all(is_receiver))
}

/// The method that a call of `member` runs, which can come from a base class.
#[salsa::tracked(returns(copy), cycle_result = |_, _, _| LocatedMethod::UNKNOWN)]
fn method_of_class<'db>(db: &'db dyn Db, member: Member<'db>) -> LocatedMethod<'db> {
    let class = *member.class(db);
    let eval = Eval::new(db, class.file(db));
    let found = eval.find_method(class, member.name(db));
    LocatedMethod {
        found,
        reach: eval.reach(),
    }
}

/// What the type hint of the field `member` says.
#[salsa::tracked(returns(ref))]
fn field_fact<'db>(db: &'db dyn Db, member: Member<'db>) -> Option<Evidence> {
    let class = *member.class(db);
    let eval = Eval::new(db, class.file(db));
    let Source::Class(class) = eval.source(class) else {
        return None;
    };
    let hint = class.body.iter().find_map(|statement| match statement {
        Stmt::AnnAssign(field) if code::is_name(&field.target, member.name(db)) => {
            Some(&*field.annotation)
        }
        _ => None,
    })?;
    let fact = eval.annotated(hint);
    Some(eval.evidence(fact))
}

impl<'db> Eval<'db> {
    fn located(&self, definition: Option<Definition<'db>>) -> Located<'db> {
        Located {
            definition,
            reach: self.reach(),
        }
    }

    fn arrive(&self, found: Located<'db>) -> Option<Definition<'db>> {
        self.widen(found.reach);
        found.definition
    }

    fn follow_import(&self, definition: Definition<'db>) -> Option<Definition<'db>> {
        match self.source(definition) {
            Source::Class(_) | Source::Function(_) => Some(definition),
            Source::Import => self.definition_of(self.sem.defined_name(definition)?.as_str()),
            _ => None,
        }
    }

    fn definition_of(&self, path: &str) -> Option<Definition<'db>> {
        let (file, name) = self.sem.first_party(path)?;
        self.widen(Reach::FILE);
        let export = Export::new(self.db, file, Name::new(name));
        self.arrive(exported_definition(self.db, export))
    }

    /// The class or function of the project that `expr` names.
    fn definition_at(&self, expr: &Expr) -> Option<Definition<'db>> {
        if let Expr::Name(name) = expr {
            let reaching = self.sem.reaching(name);
            let [definition] = reaching.definitions.as_slice() else {
                return None;
            };
            return self.follow_import(*definition);
        }
        match self.sem.qualified_name(expr) {
            Resolution::Known(path) => self.definition_of(path.as_str()),
            Resolution::Ambiguous(_) | Resolution::Unknown => None,
        }
    }

    fn is_class(&self, definition: Definition<'db>) -> bool {
        let eval = Eval::new(self.db, definition.file(self.db));
        matches!(eval.source(definition), Source::Class(_))
    }

    fn class_at(&self, expr: &Expr) -> Option<Definition<'db>> {
        self.definition_at(expr)
            .filter(|definition| self.is_class(*definition))
    }

    pub(crate) fn class_of_value(&self, value: &Expr) -> Option<Definition<'db>> {
        match value {
            Expr::Name(name) => {
                let reaching = self.sem.before(name);
                let [definition] = reaching.definitions.as_slice() else {
                    return None;
                };
                self.arrive(class_of_definition(self.db, *definition))
            }
            Expr::Call(call) => {
                let called = match self.definition_at(&call.func) {
                    Some(definition) if self.is_class(definition) => return Some(definition),
                    Some(function) => function,
                    None => {
                        let (receiver, method, _) = code::method_call(value)?;
                        let method = self.own_method(receiver, method)?;
                        if self.returns_receiver(method) {
                            return self.class_of_value(receiver);
                        }
                        method
                    }
                };
                self.arrive(class_of_result(self.db, called))
            }
            _ => None,
        }
    }

    fn class_returned(&self, function: &ast::StmtFunctionDef) -> Option<Definition<'db>> {
        if let Some(class) = function
            .returns
            .as_deref()
            .and_then(|hint| self.class_at(hint))
        {
            return Some(class);
        }
        let mut classes = code::returned(function)?
            .into_iter()
            .map(|value| self.class_of_value(value));
        let first = classes.next()??;
        classes.all(|class| class == Some(first)).then_some(first)
    }

    fn find_method(&self, class: Definition<'db>, name: &Name) -> Found<'db> {
        let Source::Class(class) = self.source(class) else {
            return Found::Unknown;
        };
        let own = (class.body.iter().rev()).find_map(|statement| match statement {
            Stmt::FunctionDef(function) if function.name.id == *name => {
                Some(self.sem.function_definition(function))
            }
            Stmt::Assign(assign)
                if (assign.targets.iter()).any(|target| code::is_name(target, name)) =>
            {
                Some(None)
            }
            Stmt::AnnAssign(field)
                if field.value.is_some() && code::is_name(&field.target, name) =>
            {
                Some(None)
            }
            _ => None,
        });
        if let Some(own) = own {
            return own.map_or(Found::Unknown, Found::Own);
        }
        let mut inherited = None;
        for base in class.bases().iter().filter(|base| !adds_no_method(base)) {
            let found = self.class_at(base).map_or(Found::Unknown, |base| {
                let located = method_of_class(self.db, Member::new(self.db, base, name.clone()));
                self.widen(located.reach);
                located.found
            });
            match (found, inherited) {
                (Found::Absent, _) => {}
                (Found::Own(method), None) => return Found::Inherited(method),
                (Found::Inherited(method), None) => inherited = Some(method),
                (Found::Own(method) | Found::Inherited(method), Some(first)) if method == first => {
                }
                _ => return Found::Unknown,
            }
        }
        inherited.map_or(Found::Absent, Found::Inherited)
    }

    /// The method `name` of the project that a call on `receiver` runs.
    pub(crate) fn own_method(&self, receiver: &Expr, name: &str) -> Option<Definition<'db>> {
        let member = Member::new(self.db, self.class_of_value(receiver)?, Name::new(name));
        let located = method_of_class(self.db, member);
        self.widen(located.reach);
        match located.found {
            Found::Own(method) | Found::Inherited(method) => Some(method),
            Found::Absent | Found::Unknown => None,
        }
    }

    pub(crate) fn returns_receiver(&self, method: Definition<'db>) -> bool {
        returns_receiver(self.db, method)
    }

    /// What the class of `object` says about its field `name`.
    pub(crate) fn field(&self, object: &Expr, name: &str) -> Option<DomainFact> {
        let member = Member::new(self.db, self.class_of_value(object)?, Name::new(name));
        let evidence = field_fact(self.db, member).as_ref()?;
        Some(self.take(evidence))
    }
}
