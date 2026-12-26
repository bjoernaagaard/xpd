//! The Salsa queries. Each answers one question about one definition or one file, and Salsa runs
//! it again only when something that it read has changed.
//!
//! A loop makes a definition depend on itself. The queries then start from "no value yet" and
//! join each round into the last one until nothing changes.

use ruff_db::files::File;
use ruff_python_ast::name::Name;
use ruff_python_ast::{self as ast, AnyParameterRef, Expr};
use ruff_text_size::{Ranged, TextRange};
use xpd_models::Class;
use xpd_python::{Db, Definition, Resolution, Source};

use crate::code;
use crate::eval::{Eval, is_builtin, is_modelled};
use crate::lattice::{ArrayFact, DomainFact, Names};
use crate::uses::{Effect, Use, mutations};

/// Which code outside the statements and type hints around a value says what it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reach {
    /// The body of a function that made the value, in this file or another one.
    pub functions: bool,
    /// Another file of the project.
    pub files: bool,
}

impl Reach {
    pub(crate) const FUNCTION: Self = Self {
        functions: true,
        files: false,
    };
    pub(crate) const FILE: Self = Self {
        functions: true,
        files: true,
    };
    const NONE: Self = Self {
        functions: false,
        files: false,
    };

    #[must_use]
    pub(crate) fn join(self, other: Self) -> Self {
        Self {
            functions: self.functions || other.functions,
            files: self.files || other.files,
        }
    }
}

/// A fact, with how far it was looked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evidence {
    pub fact: DomainFact,
    pub reach: Reach,
}

impl Evidence {
    const BOTTOM: Self = Self {
        fact: DomainFact::Bottom,
        reach: Reach::NONE,
    };

    /// Joins the round `next` of a loop into the last one. A loop can grow a number past every
    /// bound, so nothing that goes round it counts as finite.
    fn settle(last: &Self, next: Self) -> Self {
        let fact = match last.fact.clone().join(next.fact) {
            DomainFact::Array(array) => ArrayFact {
                finite: false,
                ..array
            }
            .into(),
            fact => fact,
        };
        Self {
            fact,
            reach: last.reach.join(next.reach),
        }
    }
}

/// What the name that `definition` binds holds right after it.
#[salsa::tracked(
    returns(ref),
    cycle_initial = |_, _, _, _| Evidence::BOTTOM,
    cycle_fn = |_, _, last: &Evidence, next: Evidence, _| Evidence::settle(last, next)
)]
pub fn definition_fact<'db>(db: &'db dyn Db, definition: Definition<'db>) -> Evidence {
    let eval = Eval::new(db, definition.file(db));
    let fact = eval.defined(definition);
    eval.evidence(fact)
}

/// What a call of the function `definition` returns, or what the place `slot` of the tuple that it
/// returns holds.
#[salsa::tracked(
    returns(ref),
    cycle_initial = |_, _, _, _, _| Evidence::BOTTOM,
    cycle_fn = |_, _, last: &Evidence, next: Evidence, _, _| Evidence::settle(last, next)
)]
pub fn return_fact<'db>(
    db: &'db dyn Db,
    definition: Definition<'db>,
    slot: Option<usize>,
) -> Evidence {
    let eval = Eval::new(db, definition.file(db));
    let fact = match eval.source(definition) {
        Source::Function(function)
            if (function.decorator_list.iter()).all(|own| eval.is_cache(&own.expression)) =>
        {
            eval.function_result(function, slot)
        }
        _ => DomainFact::Unknown,
    };
    eval.evidence(fact)
}

/// What a name of a module means to the code that imports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exported {
    /// The value of the name.
    pub value: DomainFact,
    /// What a call of the name gives.
    pub called: DomainFact,
    pub class: ClassKind,
}

impl Exported {
    const BOTTOM: Self = Self {
        value: DomainFact::Bottom,
        called: DomainFact::Bottom,
        class: ClassKind::Bottom,
    };

    const UNKNOWN: Self = Self {
        value: DomainFact::Unknown,
        called: DomainFact::Unknown,
        class: ClassKind::Unknown,
    };

    fn join(self, other: Self) -> Self {
        Self {
            value: self.value.join(other.value),
            called: self.called.join(other.called),
            class: self.class.join(other.class),
        }
    }
}

/// A name that a module gives to the code that imports it.
#[salsa::interned(debug)]
pub struct Export<'db> {
    pub file: File,
    #[returns(ref)]
    pub name: Name,
}

/// What `export` is. The answer holds no place in the file, so an edit
/// that keeps the answer does not run the importing files again.
#[salsa::tracked(
    returns(ref),
    cycle_initial = |_, _, _, _| Exported::BOTTOM,
    cycle_fn = |_, _, last: &Exported, next: Exported, _| last.clone().join(next)
)]
pub fn exported_fact<'db>(db: &'db dyn Db, export: Export<'db>) -> Exported {
    let eval = Eval::new(db, *export.file(db));
    let reaching = eval.sem.exported(export.name(db));
    if reaching.may_be_unbound || reaching.definitions.is_empty() {
        return Exported::UNKNOWN;
    }
    let unseen = DomainFact::after_unseen_code;
    let mut joined = Exported::BOTTOM;
    for definition in reaching.definitions {
        let one = match eval.source(definition) {
            Source::Import => eval.imported(definition).unwrap_or(Exported::UNKNOWN),
            Source::Function(_) => Exported {
                value: DomainFact::Other,
                called: unseen(return_fact(db, definition, None).fact.clone()),
                class: ClassKind::Unknown,
            },
            Source::Class(_) => {
                let class = eval.class_kind(definition);
                Exported {
                    value: DomainFact::Other,
                    called: class.instance(),
                    class,
                }
            }
            _ => Exported {
                value: unseen(definition_fact(db, definition).fact.clone()),
                ..Exported::UNKNOWN
            },
        };
        joined = joined.join(one);
    }
    joined
}

/// Where the instances of a class get their methods from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClassKind {
    /// No answer yet, while classes that inherit from each other are read.
    Bottom,
    /// It is a modelled class of a library, or inherits from one.
    Library(&'static Class),
    /// It and everything that it inherits from is code of the project or a plain Python class.
    Project,
    Unknown,
}

impl ClassKind {
    fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Bottom, kind) | (kind, Self::Bottom) => kind,
            (first, second) if first == second => first,
            _ => Self::Unknown,
        }
    }

    fn with_base(self, base: Self) -> Self {
        match (self, base) {
            (Self::Library(class), _) | (_, Self::Library(class)) => Self::Library(class),
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::Bottom, _) | (_, Self::Bottom) => Self::Bottom,
            (Self::Project, Self::Project) => Self::Project,
        }
    }

    pub(crate) fn instance(self) -> DomainFact {
        match self {
            Self::Bottom => DomainFact::Bottom,
            Self::Library(class) => DomainFact::of_shape(class.library, class.shape),
            Self::Project => DomainFact::Other,
            Self::Unknown => DomainFact::Unknown,
        }
    }
}

const PLAIN_BASES: [&str; 8] = [
    "abc.ABC",
    "enum.Enum",
    "enum.IntEnum",
    "enum.StrEnum",
    "typing.Generic",
    "typing.NamedTuple",
    "typing.Protocol",
    "typing.TypedDict",
];

/// The kind of a class, with the code that it was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClassEvidence {
    pub kind: ClassKind,
    pub reach: Reach,
}

/// Where the instances of the class `definition` get their methods from.
#[salsa::tracked(
    returns(copy),
    cycle_initial = |_, _, _, _| ClassEvidence { kind: ClassKind::Bottom, reach: Reach::NONE },
    cycle_fn = |_, _, last: &ClassEvidence, next: ClassEvidence, _| ClassEvidence {
        kind: last.kind.join(next.kind),
        reach: last.reach.join(next.reach),
    }
)]
pub fn class_kind<'db>(db: &'db dyn Db, definition: Definition<'db>) -> ClassEvidence {
    let eval = Eval::new(db, definition.file(db));
    let kind = eval.kind_of_class(definition);
    ClassEvidence {
        kind,
        reach: eval.reach(),
    }
}

impl<'db> Eval<'db> {
    fn is_cache(&self, decorator: &Expr) -> bool {
        let named = (decorator.as_call_expr()).map_or(decorator, |call| &*call.func);
        matches!(self.sem.qualified_name(named), Resolution::Known(path)
            if matches!(path.as_str(), "functools.cache" | "functools.lru_cache"))
    }

    pub(crate) fn class_kind(&self, definition: Definition<'db>) -> ClassKind {
        let evidence = class_kind(self.db, definition);
        self.widen(evidence.reach);
        evidence.kind
    }

    fn kind_of_class(&self, definition: Definition<'db>) -> ClassKind {
        let Source::Class(class) = self.source(definition) else {
            return ClassKind::Unknown;
        };
        if let Some(name) = self.sem.defined_name(definition) {
            let name = name.as_str();
            if name.starts_with("builtins.") {
                return ClassKind::Project;
            }
            if let Some(class) = xpd_models::class(name) {
                return ClassKind::Library(class);
            }
            if is_modelled(name) {
                return ClassKind::Unknown;
            }
        }
        let mut kind = ClassKind::Project;
        for base in class.bases() {
            kind = kind.with_base(self.class_of_hint(base));
        }
        kind
    }

    pub(crate) fn class_of_hint(&self, expr: &Expr) -> ClassKind {
        let named = match expr {
            Expr::Subscript(subscript) => &*subscript.value,
            _ => expr,
        };
        if let Expr::Name(name) = named {
            let reaching = self.sem.reaching(name);
            if reaching.definitions.is_empty() && is_builtin(&name.id) {
                return ClassKind::Project;
            }
            if let [definition] = reaching.definitions.as_slice()
                && matches!(self.source(*definition), Source::Class(_))
            {
                return self.class_kind(*definition);
            }
        }
        let Resolution::Known(path) = self.sem.qualified_name(named) else {
            return ClassKind::Unknown;
        };
        if PLAIN_BASES.contains(&path.as_str()) {
            return ClassKind::Project;
        }
        if let Some(class) = xpd_models::class(path.as_str()) {
            return ClassKind::Library(class);
        }
        self.project_export(path.as_str())
            .map_or(ClassKind::Unknown, |found| found.class)
    }
}

/// What a call of a function does with the objects that the caller passes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EffectSummary {
    /// The parameters whose object the function may change, or hand to code that may.
    pub changes: Names,
}

/// What a call of the function `definition` does with its arguments.
#[salsa::tracked(
    returns(ref),
    cycle_initial = |_, _, _, _| EffectSummary::default(),
    cycle_fn = |_, _, last: &EffectSummary, mut next: EffectSummary, _| {
        next.changes.extend(last.changes.iter().cloned());
        next
    }
)]
pub fn function_effects<'db>(db: &'db dyn Db, definition: Definition<'db>) -> EffectSummary {
    let eval = Eval::new(db, definition.file(db));
    let Source::Function(function) = eval.source(definition) else {
        return EffectSummary::default();
    };
    let index = mutations(db, eval.file);
    let owner = Some(function.start());
    let is_parameter = |found: Definition<'db>| {
        matches!(eval.source(found), Source::Parameter { function: own, .. }
            if own.range() == function.range())
    };
    let changes = (function.parameters.iter())
        .map(AnyParameterRef::name)
        .filter(|name| {
            index
                .within(owner, name)
                .any(|found| eval.may_change(found))
                || (index.nested(owner, function.range(), name))
                    .any(|found| eval.may_change(found) && eval.captures(found, is_parameter))
        })
        .map(|name| name.id.clone())
        .collect();
    EffectSummary { changes }
}

impl<'db> Eval<'db> {
    pub(crate) fn may_change(&self, found: &Use) -> bool {
        matches!(found.effect, Effect::Aliased(_) | Effect::Shared) || self.changes(found)
    }

    pub(crate) fn changes(&self, found: &Use) -> bool {
        match found.effect {
            Effect::Write(_) | Effect::Reshape => true,
            Effect::Passed(call) => self.call_may_change(call, found.range),
            Effect::Read | Effect::Bind | Effect::Aliased(_) | Effect::Shared => false,
        }
    }

    /// Whether the use may give an array another shape. Code outside the file is trusted not to:
    /// a function that reshapes its argument in place is rare, and this fact is common.
    pub(crate) fn may_reshape(&self, found: &Use) -> bool {
        match found.effect {
            Effect::Reshape | Effect::Shared | Effect::Aliased(_) => true,
            Effect::Passed(call) => {
                let call = self.expression_at(call).and_then(Expr::as_call_expr);
                call.is_some_and(|call| self.called_function(call).is_some()) && self.changes(found)
            }
            Effect::Read | Effect::Write(_) | Effect::Bind => false,
        }
    }

    fn called_function(
        &self,
        call: &ast::ExprCall,
    ) -> Option<(Definition<'db>, &ast::StmtFunctionDef)> {
        let reaching = self.sem.reaching(call.func.as_name_expr()?);
        let [definition] = reaching.definitions.as_slice() else {
            return None;
        };
        match self.source(*definition) {
            Source::Function(function) => Some((*definition, function)),
            _ => None,
        }
    }

    /// Whether the name at `found`, in a nested function, means a definition of an outer one that
    /// `is_own` accepts.
    pub(crate) fn captures(&self, found: &Use, is_own: impl Fn(Definition<'db>) -> bool) -> bool {
        let Some(Expr::Name(name)) = self.expression_at(found.range) else {
            return true;
        };
        let reaching = self.sem.reaching(name);
        reaching.outside_function && reaching.definitions.into_iter().any(is_own)
    }

    pub(crate) fn call_may_change(&self, call: TextRange, argument: TextRange) -> bool {
        let Some(call) = self.expression_at(call).and_then(Expr::as_call_expr) else {
            return true;
        };
        let callee = match &*call.func {
            Expr::Attribute(attribute) => attribute.attr.as_str(),
            Expr::Name(name) => name.id.as_str(),
            _ => return true,
        };
        if xpd_models::sets::pandas::READ_ONLY_CALLEES.contains(&callee) {
            return false;
        }
        if let Resolution::Known(path) = self.sem.qualified_name(&call.func)
            && let Some(function) = path.as_str().strip_prefix("numpy.")
        {
            return code::passes_options(call)
                || code::keyword(call, "out").is_some()
                || xpd_models::sets::numpy::ARGUMENT_WRITERS.contains(&function);
        }
        let Some((definition, function)) = self.called_function(call) else {
            return true;
        };
        filled_parameter(call, argument, function).is_none_or(|parameter| {
            function_effects(self.db, definition)
                .changes
                .contains(&parameter)
        })
    }
}

fn filled_parameter(
    call: &ast::ExprCall,
    argument: TextRange,
    function: &ast::StmtFunctionDef,
) -> Option<Name> {
    if code::passes_splat(call) || !function.decorator_list.is_empty() {
        return None;
    }
    let parameters = &function.parameters;
    if let Some(keyword) =
        (call.arguments.keywords.iter()).find(|keyword| keyword.value.range() == argument)
    {
        let name = &keyword.arg.as_ref()?.id;
        return (parameters.args.iter().chain(&parameters.kwonlyargs))
            .any(|parameter| parameter.name().id == *name)
            .then(|| name.clone());
    }
    let position = (call.arguments.args.iter()).position(|own| own.range() == argument)?;
    parameters
        .posonlyargs
        .iter()
        .chain(&parameters.args)
        .nth(position)
        .map(|parameter| parameter.name().id.clone())
}
