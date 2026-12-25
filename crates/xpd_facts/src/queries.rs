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
use crate::eval::Eval;
use crate::lattice::{ArrayFact, DomainFact, Names};
use crate::uses::{Effect, mutations};

/// How far from a value the code stands that says what the value is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reach {
    /// The statements and the type hints around it.
    Statements,
    /// The body of a function of the same file that made it.
    Functions,
    /// Another file of the project.
    Files,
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
        reach: Reach::Statements,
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
            reach: last.reach.max(next.reach),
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
        Source::Function(function) if function.decorator_list.is_empty() => {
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
                let class = class_kind(db, definition);
                Exported {
                    value: DomainFact::Other,
                    called: class.instance(),
                    class: *class,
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

    /// Adds a base class. One library base decides, and an unknown one leaves the class open.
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

/// Bases of the standard library that add no method of a modelled library.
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

/// Where the instances of the class `definition` get their methods from.
#[salsa::tracked(
    returns(ref),
    cycle_initial = |_, _, _, _| ClassKind::Bottom,
    cycle_fn = |_, _, last: &ClassKind, next: ClassKind, _| last.join(next)
)]
pub fn class_kind<'db>(db: &'db dyn Db, definition: Definition<'db>) -> ClassKind {
    let eval = Eval::new(db, definition.file(db));
    let Source::Class(class) = eval.source(definition) else {
        return ClassKind::Unknown;
    };
    let mut kind = ClassKind::Project;
    for base in class.bases() {
        kind = kind.with_base(eval.class_named(base));
    }
    kind
}

impl Eval<'_> {
    /// Where the instances of the class that `expr` names get their methods from.
    pub(crate) fn class_named(&self, expr: &Expr) -> ClassKind {
        let named = match expr {
            Expr::Subscript(subscript) => &*subscript.value,
            _ => expr,
        };
        if let Expr::Name(name) = named {
            let reaching = self.sem.reaching(name);
            if reaching.definitions.is_empty() && !reaching.may_be_unbound {
                return ClassKind::Project;
            }
            if let [definition] = reaching.definitions.as_slice()
                && matches!(self.source(*definition), Source::Class(_))
            {
                return *class_kind(self.db, *definition);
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
    let changes = (function.parameters.iter())
        .map(AnyParameterRef::name)
        .filter(|name| eval.changes_object(index.within(Some(function.start()), name)))
        .map(|name| name.id.clone())
        .collect();
    EffectSummary { changes }
}

impl Eval<'_> {
    /// Whether one of `uses` of an object changes the object, keeps it, or passes it to code that
    /// may change it.
    fn changes_object<'u>(&self, mut uses: impl Iterator<Item = &'u crate::uses::Use>) -> bool {
        uses.any(|found| match &found.effect {
            Effect::Read | Effect::Bind => false,
            Effect::Write(_) | Effect::Aliased(_) | Effect::Shared => true,
            Effect::Passed(call) => self.call_may_change(*call, found.range),
        })
    }

    /// Whether the call at `call` may change the object that it gets as the argument at
    /// `argument`.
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
        let Expr::Name(name) = &*call.func else {
            return true;
        };
        let reaching = self.sem.reaching(name);
        let [definition] = reaching.definitions.as_slice() else {
            return true;
        };
        let Source::Function(function) = self.source(*definition) else {
            return true;
        };
        filled_parameter(call, argument, function).is_none_or(|parameter| {
            function_effects(self.db, *definition)
                .changes
                .contains(&parameter)
        })
    }
}

/// The parameter of `function` that the argument at `argument` of `call` fills.
fn filled_parameter(
    call: &ast::ExprCall,
    argument: TextRange,
    function: &ast::StmtFunctionDef,
) -> Option<Name> {
    if code::passes_splat(call) || !function.decorator_list.is_empty() {
        return None;
    }
    if let Some(keyword) =
        (call.arguments.keywords.iter()).find(|keyword| keyword.value.range() == argument)
    {
        return keyword.arg.as_ref().map(|name| name.id.clone());
    }
    let position = (call.arguments.args.iter()).position(|own| own.range() == argument)?;
    let parameters = &function.parameters;
    parameters
        .posonlyargs
        .iter()
        .chain(&parameters.args)
        .nth(position)
        .map(|parameter| parameter.name().id.clone())
}
