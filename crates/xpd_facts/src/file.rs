//! The questions that a lint rule asks about the bytes that it matched.

use std::cell::{Cell, OnceCell};
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ruff_db::files::{File, system_path_to_file};
use ruff_db::source::source_text;
use ruff_db::system::{OsSystem, System, SystemPath, SystemPathBuf};
use ruff_python_ast::{self as ast, AnyParameterRef, Expr, Stmt};
use ruff_text_size::{Ranged, TextRange, TextSize};
use serde::Deserialize;
use xpd_db::{Environment, OverlaySystem};
use xpd_models::{Dtype, STUBS, Shape, sets};
use xpd_python::{Definition, ProjectDatabase, Resolution, Source};

use crate::array::is_pure;
use crate::code;
use crate::eval::{Callee, Eval};
use crate::lattice::{DomainFact, Truth, dtype_satisfies};
use crate::uses::{Effect, loops_around, mutations, uses_between};

const MODELS: &str = "/__xpd_models__";

/// What `metadata.frame` asks about a captured value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// A name that the statements around it show to hold a pandas `DataFrame`. A frame that a
    /// function of the project returns does not count, because the reader does not see it there.
    Any,
    /// A name that holds the `DataFrame` that the caller passed: a parameter with that type hint,
    /// which nothing binds again before the use.
    Parameter,
    /// Any expression that is a pandas `DataFrame`.
    Frame,
    /// Any expression that is a pandas `DataFrame` or `Series`.
    Pandas,
    /// Any expression that is a pandas `Series` or `Index`.
    Vector,
    /// A name that holds a `DataFrame` which its own function or module made, and which no other
    /// name, container, closure or lazy pandas object can reach before the use. Writing to it in
    /// place and binding the name to a new frame then look the same to the rest of the code.
    Owned,
}

/// A dtype that `metadata.array` can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RequiredDtype {
    Bool,
    Int,
    RealFloat,
    Float64,
    Real,
}

impl RequiredDtype {
    fn accepts(self, own: Dtype) -> bool {
        let required = match self {
            Self::Bool => Dtype::Bool,
            Self::Int => Dtype::Int,
            Self::RealFloat => Dtype::RealFloat,
            Self::Float64 => Dtype::Float64,
            Self::Real => Dtype::Real,
        };
        dtype_satisfies(own, required)
    }
}

/// What `metadata.array` asks about a captured value.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is one key of the YAML mapping"
)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArrayReq {
    #[serde(default)]
    pub array: bool,
    #[serde(default)]
    pub sequence: bool,
    pub dtype: Option<RequiredDtype>,
    /// The value must have one of these dtypes, as `[bool, int, float64]` for an input whose mean
    /// is always an `np.float64`.
    #[serde(default)]
    pub any_dtype: Vec<RequiredDtype>,
    /// The value must be a number and not an array: `float()` of an array of one element is no
    /// no-op.
    #[serde(default)]
    pub scalar: bool,
    pub ndim: Option<u8>,
    #[serde(default)]
    pub finite: bool,
    #[serde(default)]
    pub pure: bool,
    /// An index such as `-$K` that a check before the use proves to exist.
    pub guarded_index: Option<String>,
}

/// One place that a name gets its value from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    /// The bytes of the type hint.
    pub annotation: Option<Range<usize>>,
    /// The bytes of each value: the one that is assigned, or the argument of every call for a
    /// parameter. `None` when the file does not show them all.
    pub values: Option<Vec<Range<usize>>>,
}

/// One step of [`FileFacts::explain`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub range: Range<usize>,
    pub fact: DomainFact,
}

/// The database that the files of one run share.
pub struct FactsHost {
    root: SystemPathBuf,
    system: OverlaySystem,
    /// Each file takes a clone, and nothing writes to the database while clones live.
    db: Mutex<Option<ProjectDatabase>>,
    unsaved: AtomicUsize,
}

impl FactsHost {
    /// A host for the project at `root`, whose own imports the facts follow.
    pub fn new(root: &Path) -> Self {
        let root = std::path::absolute(root)
            .ok()
            .filter(|root| root.is_dir())
            .and_then(|root| SystemPathBuf::from_path_buf(root).ok())
            .unwrap_or_else(|| SystemPathBuf::from("/"));
        let system = Arc::new(OsSystem::new(&root));
        Self::with_system(system, &root)
    }

    /// A host that reads files through `system`.
    pub fn with_system(system: Arc<dyn System>, root: &SystemPath) -> Self {
        Self {
            root: root.to_path_buf(),
            system: OverlaySystem::new(system),
            db: Mutex::new(None),
            unsaved: AtomicUsize::new(0),
        }
    }

    fn database(&self) -> ProjectDatabase {
        let mut shared = self.db.lock().unwrap_or_else(PoisonError::into_inner);
        shared.get_or_insert_with(|| self.open()).clone()
    }

    fn open(&self) -> ProjectDatabase {
        let models = SystemPath::new(MODELS);
        for (path, text) in STUBS {
            self.system
                .set(&models.join(path), text)
                .expect("a stub has a valid path in memory");
        }
        let environment = Environment {
            site_packages: vec![models.to_path_buf()],
            ..Environment::default()
        };
        ProjectDatabase::new(self.system.clone(), &self.root, environment)
            .expect("the root and the stub folder exist")
    }

    /// The facts of a Python file that holds `text`. `path` is where the file is, from which its
    /// relative imports resolve.
    pub fn file(&self, path: Option<&Path>, text: &str) -> FileFacts {
        let db = self.database();
        let path = path
            .and_then(|path| std::path::absolute(path).ok())
            .and_then(|path| SystemPathBuf::from_path_buf(path).ok());
        let saved = path
            .as_ref()
            .filter(|path| matches!(path.extension(), Some("py" | "pyi")))
            .and_then(|path| system_path_to_file(&db, path).ok())
            .filter(|file| source_text(&db, *file).as_str() == text);
        let file = saved.unwrap_or_else(|| self.unsaved(&db, path.as_deref(), text));
        FileFacts {
            db,
            file,
            crossed: Cell::new(false),
            type_queries: Cell::new(0),
            sees_project_classes: OnceCell::new(),
        }
    }

    /// A file of its own for `text`, next to `path`. Its path is new, so no other clone of the
    /// database has read it.
    fn unsaved(&self, db: &ProjectDatabase, path: Option<&SystemPath>, text: &str) -> File {
        let folder = path.and_then(SystemPath::parent).unwrap_or(&self.root);
        let stem = path.and_then(SystemPath::file_stem).unwrap_or("text");
        let path = loop {
            let number = self.unsaved.fetch_add(1, Ordering::Relaxed);
            let path = folder.join(format!("{stem}_xpd_{number}.py"));
            if !self.system.path_exists(&path) {
                break path;
            }
        };
        self.system
            .set_unlisted(&path, text)
            .expect("a new file can be put in memory");
        system_path_to_file(db, &path).expect("the text was just put there")
    }
}

/// The facts of one file. Ranges are bytes of its text.
pub struct FileFacts {
    db: ProjectDatabase,
    file: File,
    crossed: Cell<bool>,
    type_queries: Cell<usize>,
    /// A file without a class of its own and without imports of the project holds no object of a
    /// project class, so nothing has to ask ty for the type of a value.
    sees_project_classes: OnceCell<bool>,
}

fn text_range(range: &Range<usize>) -> Option<TextRange> {
    let start = TextSize::try_from(range.start).ok()?;
    let end = TextSize::try_from(range.end).ok()?;
    (start <= end).then(|| TextRange::new(start, end))
}

impl FileFacts {
    fn ask<T>(
        &self,
        range: &Range<usize>,
        question: impl FnOnce(&Eval<'_>, &Expr) -> Option<T>,
    ) -> Option<T> {
        let eval = Eval::new(&self.db, self.file);
        let answer =
            text_range(range).and_then(|range| question(&eval, eval.expression_at(range)?));
        self.note(&eval);
        answer
    }

    fn note(&self, eval: &Eval<'_>) {
        if eval.reach().files {
            self.crossed.set(true);
        }
    }

    /// Whether an answer so far depends on another file of the project.
    pub fn depends_on_other_files(&self) -> bool {
        self.crossed.get()
    }

    /// How often ty was asked for a type, because the flow of the file did not say what a value is.
    pub fn type_queries(&self) -> usize {
        self.type_queries.get()
    }

    /// What the expression at `range` is, by the flow of the file alone.
    pub fn flow(&self, range: &Range<usize>) -> DomainFact {
        self.ask(range, |eval, expr| Some(eval.fact(expr)))
            .unwrap_or(DomainFact::Unknown)
    }

    /// What the expression at `range` is, by its flow, or by its type when the flow does not say.
    pub fn fact(&self, range: &Range<usize>) -> DomainFact {
        self.ask(range, |eval, expr| Some(self.known(eval, expr)))
            .unwrap_or(DomainFact::Unknown)
    }

    fn known(&self, eval: &Eval<'_>, expr: &Expr) -> DomainFact {
        match eval.fact(expr) {
            DomainFact::Unknown | DomainFact::Bottom => self.typed(eval, expr),
            fact => fact,
        }
    }

    fn typed(&self, eval: &Eval<'_>, expr: &Expr) -> DomainFact {
        if self.type_queries.replace(self.type_queries.get() + 1) == 0
            && eval.sem.imports_first_party()
        {
            self.crossed.set(true);
        }
        let classes = match eval.sem.class_definition_of(expr) {
            Resolution::Known(class) => vec![class],
            Resolution::Ambiguous(classes) => classes,
            Resolution::Unknown => return DomainFact::Unknown,
        };
        let mut joined = DomainFact::Bottom;
        for class in classes {
            joined = joined.join(eval.class_kind(class).instance());
        }
        joined
    }

    /// Whether the value at `range` has the role `role`.
    pub fn frame(&self, range: &Range<usize>, role: Role) -> Truth {
        let table =
            |fact: &DomainFact, holds: &dyn Fn(&crate::lattice::TableFact) -> bool| match fact {
                DomainFact::Table(table) if holds(table) => Truth::Yes,
                DomainFact::Table(table) if table.shape.is_some() => Truth::No,
                DomainFact::Estimator(_) | DomainFact::Figure | DomainFact::Other => Truth::No,
                DomainFact::Array(array) if array.array => Truth::No,
                DomainFact::Bottom => Truth::Bottom,
                _ => Truth::Unknown,
            };
        self.ask(range, |eval, expr| {
            let known = || self.known(eval, expr);
            Some(match role {
                Role::Frame => table(&known(), &|own| own.is_pandas(Shape::Frame)),
                Role::Pandas => table(&known(), &|own| own.is_pandas(Shape::FrameOrSeries)),
                Role::Vector => table(&known(), &|own| {
                    own.is_pandas(Shape::Series) || own.is_pandas(Shape::Index)
                }),
                Role::Any if expr.is_name_expr() => {
                    match table(&eval.fact(expr), &|own| own.is_pandas(Shape::Frame)) {
                        Truth::Yes if eval.reach().functions => Truth::Unknown,
                        answer => answer,
                    }
                }
                Role::Any => Truth::No,
                Role::Parameter => truth(is_passed_frame(eval, expr)),
                Role::Owned => truth(is_owned(eval, expr)),
            })
        })
        .unwrap_or(Truth::Unknown)
    }

    /// Whether the value at `range` meets `required`. `index` is what `guardedIndex` stands for.
    pub fn array(&self, range: &Range<usize>, required: &ArrayReq, index: Option<i64>) -> bool {
        self.ask(range, |eval, expr| {
            if required.pure && !is_pure(eval, expr) {
                return Some(false);
            }
            let array = eval.fact(expr).array();
            let has_dtype =
                |wanted: &RequiredDtype| array.dtype.is_some_and(|own| wanted.accepts(own));
            Some(
                (!required.array || array.array)
                    && (!required.sequence || array.sequence || array.array)
                    && required.dtype.as_ref().is_none_or(has_dtype)
                    && (required.any_dtype.is_empty() || required.any_dtype.iter().any(has_dtype))
                    && (!required.scalar || (!array.array && array.ndim == Some(0)))
                    && (required.ndim.is_none() || required.ndim == array.ndim)
                    && (!required.finite || array.finite)
                    && (required.guarded_index.is_none()
                        || (index.zip(expr.as_name_expr()))
                            .is_some_and(|(index, name)| eval.has_element(name, index))),
            )
        })
        .unwrap_or(false)
    }

    /// Whether the join call at `range` cannot repeat a row of the side that it keeps.
    pub fn join_keeps_rows(&self, range: &Range<usize>) -> bool {
        self.ask(range, |eval, expr| {
            Some(eval.join_keeps_rows(expr.as_call_expr()?))
        })
        .unwrap_or(false)
    }

    /// Whether the value at `range` is certainly none of a modelled library.
    pub fn is_foreign(&self, range: &Range<usize>) -> bool {
        self.ask(range, |eval, expr| {
            if !matches!(
                eval.sem.qualified_name(expr),
                Resolution::Unknown | Resolution::Ambiguous(_)
            ) {
                return Some(false);
            }
            Some(self.known(eval, expr) == DomainFact::Other)
        })
        .unwrap_or(false)
    }

    /// Whether the name at `range` is a function or class that Python itself provides.
    pub fn is_builtin(&self, range: &Range<usize>) -> bool {
        self.ask(range, |eval, expr| {
            Some(matches!(eval.callee(expr), Callee::Builtin))
        })
        .unwrap_or(false)
    }

    /// Whether the value at `range` is an object of a class that the project defines and that
    /// inherits from no modelled library.
    pub fn is_project_object(&self, range: &Range<usize>) -> bool {
        let sees_classes = self.sees_project_classes.get_or_init(|| {
            let sem = Eval::new(&self.db, self.file).sem;
            sem.defines_class() || sem.imports_first_party()
        });
        *sees_classes
            && self.is_foreign(range)
            && self
                .ask(range, |eval, expr| {
                    Some(eval.class_of_value(expr).is_some() || is_typed_by_project(eval, expr))
                })
                .unwrap_or(false)
    }

    /// Where the name at `range` gets its value from. `None` when something other than a plain
    /// assignment or a parameter binds it on some path.
    pub fn origins(&self, range: &Range<usize>) -> Option<Vec<Origin>> {
        self.ask(range, |eval, expr| {
            let reaching = eval.sem.before(expr.as_name_expr()?);
            if reaching.may_be_unbound || reaching.outside_function {
                return None;
            }
            reaching
                .definitions
                .into_iter()
                .map(|definition| match eval.source(definition) {
                    Source::Assigned { value, annotation } => Some(Origin {
                        annotation: annotation.map(|hint| hint.range().to_std_range()),
                        values: Some(vec![value.range().to_std_range()]),
                    }),
                    Source::Parameter {
                        function,
                        parameter,
                        position,
                        variadic: false,
                    } => Some(Origin {
                        annotation: (parameter.annotation.as_ref())
                            .map(|hint| hint.range().to_std_range()),
                        values: passed(eval, function, &parameter.name, position),
                    }),
                    _ => None,
                })
                .collect()
        })
    }

    /// The bytes of the one value that the name at `range` holds, when a single assignment in the
    /// same function gives it. `None` for a parameter.
    pub fn assigned_value(&self, range: &Range<usize>) -> Option<Range<usize>> {
        self.ask(range, |eval, expr| {
            let reaching = eval.sem.before(expr.as_name_expr()?);
            let [definition] = reaching.definitions.as_slice() else {
                return None;
            };
            if reaching.may_be_unbound || reaching.outside_function {
                return None;
            }
            match eval.source(*definition) {
                Source::Assigned { value, .. } => Some(value.range().to_std_range()),
                _ => None,
            }
        })
    }

    /// The dotted path that the expression at `range` names through the imports of the file, as
    /// `numpy.linalg.inv` for `np.linalg.inv`.
    pub fn qualified_name(&self, range: &Range<usize>) -> Option<String> {
        self.ask(range, |eval, expr| match eval.sem.qualified_name(expr) {
            Resolution::Known(path) => Some(path.as_str().to_owned()),
            Resolution::Ambiguous(_) | Resolution::Unknown => None,
        })
    }

    /// Whether the expression at `range` starts at a name that an import of `module` binds, as
    /// `px.bar(...).update_layout` starts at `px`.
    pub fn starts_at_import(&self, range: &Range<usize>, module: &str) -> bool {
        self.ask(range, |eval, expr| {
            let mut start = expr;
            loop {
                start = match start {
                    Expr::Call(call) => &call.func,
                    Expr::Attribute(attribute) => &attribute.value,
                    Expr::Name(_) => break,
                    _ => return None,
                };
            }
            let Resolution::Known(path) = eval.sem.qualified_name(start) else {
                return None;
            };
            let imported = (eval.sem.reaching(start.as_name_expr()?).definitions.iter())
                .all(|definition| matches!(eval.source(*definition), Source::Import));
            Some(
                imported
                    && (path.as_str().strip_prefix(module))
                        .is_some_and(|tail| tail.is_empty() || tail.starts_with('.')),
            )
        })
        .unwrap_or(false)
    }

    /// Whether every use of the import alias at `alias` inside `context` still names what that
    /// import binds.
    pub fn alias_holds(&self, alias: &Range<usize>, context: &Range<usize>) -> bool {
        let eval = Eval::new(&self.db, self.file);
        let (Some(alias), Some(context)) = (text_range(alias), text_range(context)) else {
            return false;
        };
        let Some((name, definition)) = eval.alias_at(alias) else {
            return false;
        };
        let bound = eval.sem.defined_name(definition);
        mutations(&self.db, self.file)
            .uses(&name)
            .filter(|found| context.contains_range(found.range) && found.effect != Effect::Bind)
            .all(|found| {
                (eval.expression_at(found.range)).is_some_and(|expr| {
                    match eval.sem.qualified_name(expr) {
                        Resolution::Known(path) => Some(path) == bound,
                        Resolution::Ambiguous(_) | Resolution::Unknown => false,
                    }
                })
            })
    }

    /// The first statement at the top of the module that assigns or writes a frame, when the
    /// module has at least `least` of them and no function that takes a frame.
    pub fn script_start(&self, least: usize) -> Option<Range<usize>> {
        let eval = Eval::new(&self.db, self.file);
        let mut steps = eval
            .module()
            .iter()
            .filter(|statement| makes_or_writes_frame(&eval, statement));
        let first = steps.next()?;
        let long_enough = steps.count() + 1 >= least;
        let starts = long_enough && !takes_frames(&eval);
        self.note(&eval);
        starts.then(|| first.range().to_std_range())
    }

    /// How the fact of the expression at `range` comes about: the expression, and then each value
    /// that reaches it, nearest first. Nothing of this is kept.
    pub fn explain(&self, range: &Range<usize>) -> Vec<Step> {
        let mut steps: Vec<Step> = Vec::new();
        let mut open = vec![range.clone()];
        while let Some(range) = open.pop() {
            if steps.iter().any(|step| step.range == range) {
                continue;
            }
            let fact = self.flow(&range);
            for name in self.names_in(&range) {
                for origin in self.origins(&name).into_iter().flatten() {
                    open.extend(origin.annotation);
                    open.extend(origin.values.into_iter().flatten());
                }
            }
            steps.push(Step { range, fact });
        }
        steps
    }

    fn names_in(&self, range: &Range<usize>) -> Vec<Range<usize>> {
        self.ask(range, |_, expr| {
            let mut names = Vec::new();
            let mut open = vec![expr];
            while let Some(expr) = open.pop() {
                match expr {
                    Expr::Name(name) => names.push(name.range().to_std_range()),
                    Expr::Call(call) => {
                        open.push(&call.func);
                        open.extend(&call.arguments.args);
                    }
                    Expr::Attribute(attribute) => open.push(&attribute.value),
                    Expr::Subscript(subscript) => open.push(&subscript.value),
                    Expr::BinOp(operation) => open.extend([&*operation.left, &*operation.right]),
                    Expr::List(list) => open.extend(&list.elts),
                    _ => {}
                }
            }
            Some(names)
        })
        .unwrap_or_default()
    }
}

fn truth(proven: bool) -> Truth {
    if proven { Truth::Yes } else { Truth::Unknown }
}

fn is_frame(fact: &DomainFact) -> bool {
    fact.table()
        .is_some_and(|table| table.is_pandas(Shape::Frame))
}

fn is_typed_by_project(eval: &Eval<'_>, expr: &Expr) -> bool {
    let Resolution::Known(class) = eval.sem.class_definition_of(expr) else {
        return false;
    };
    class.file(eval.db) == eval.file
        || (eval.sem.defined_name(class))
            .is_some_and(|name| eval.sem.first_party(name.as_str()).is_some())
}

fn is_passed_frame(eval: &Eval<'_>, expr: &Expr) -> bool {
    let Expr::Name(name) = expr else {
        return false;
    };
    let reaching = eval.sem.before(name);
    let [definition] = reaching.definitions.as_slice() else {
        return false;
    };
    !reaching.may_be_unbound
        && !reaching.outside_function
        && matches!(
            eval.source(*definition),
            Source::Parameter { parameter, .. }
                if (parameter.annotation.as_ref())
                    .is_some_and(|hint| is_frame(&eval.annotated(hint)))
        )
}

fn is_owned(eval: &Eval<'_>, expr: &Expr) -> bool {
    let Expr::Name(name) = expr else {
        return false;
    };
    let reaching = eval.sem.before(name);
    let [definition] = reaching.definitions.as_slice() else {
        return false;
    };
    let Source::Assigned {
        value,
        annotation: None,
    } = eval.source(*definition)
    else {
        return false;
    };
    if reaching.may_be_unbound
        || reaching.outside_function
        || !is_only_target(eval, *definition)
        || !makes_new_object(eval, value)
        || !is_frame(&eval.fact(value))
    {
        return false;
    }
    let levels = eval.levels(name.start());
    let owner = Eval::owner(&levels);
    let index = mutations(eval.db, eval.file);
    if index.is_global_or_nonlocal(&name.id)
        || (index.nested(owner, Eval::body(&levels), &name.id).next()).is_some()
        || index.within(owner, &name.id).any(|found| found.deferred)
    {
        return false;
    }
    let since = eval.bound_at(*definition);
    let until = Eval::statement_start(&levels, name.start());
    let loops = loops_around(&levels, since, until);
    uses_between(index.within(owner, &name.id), since, until, &loops)
        .all(|found| found.effect == Effect::Read || found.effect.is_write())
}

/// Whether the statement of `definition` gives its value to one name and nothing else, unlike
/// `a = b = f()` and `keep(b := f())`.
fn is_only_target<'db>(eval: &Eval<'db>, definition: Definition<'db>) -> bool {
    let start = definition.full_range(eval.db, &eval.parsed).range().start();
    let levels = eval.levels(start);
    let statement = levels.last().and_then(|level| level.statement());
    matches!(statement, Some(Stmt::Assign(assign))
        if matches!(assign.targets.as_slice(), [Expr::Name(target)] if target.start() == start))
}

/// Whether `value` is an operation of the library itself. A function of the project can return an
/// object that it keeps.
fn makes_new_object(eval: &Eval<'_>, value: &Expr) -> bool {
    let is_table = |expr: &Expr| eval.fact(expr).table().is_some();
    match value {
        Expr::Subscript(subscript) => match &*subscript.value {
            Expr::Attribute(indexer) => is_table(&subscript.value) || is_table(&indexer.value),
            object => is_table(object),
        },
        Expr::Call(call) => match &*call.func {
            Expr::Attribute(function)
                if !sets::pandas::LEAKING_ATTRIBUTES.contains(&function.attr.as_str()) =>
            {
                match eval.callee(&call.func) {
                    Callee::Library(_) => true,
                    Callee::Unresolved => is_table(&function.value),
                    Callee::Local(_) | Callee::Project(_) | Callee::Builtin => false,
                }
            }
            _ => false,
        },
        _ => false,
    }
}

fn passed(
    eval: &Eval<'_>,
    function: &ast::StmtFunctionDef,
    name: &str,
    position: Option<usize>,
) -> Option<Vec<Range<usize>>> {
    if !function.decorator_list.is_empty() || eval.class_of_method(function).is_some() {
        return None;
    }
    mutations(eval.db, eval.file)
        .uses(&function.name)
        .map(|found| {
            let call = eval.expression_at(found.called?)?.as_call_expr()?;
            if code::passes_splat(call) {
                return None;
            }
            let argument =
                code::keyword(call, name).or_else(|| code::positional(call, position?))?;
            Some(argument.range().to_std_range())
        })
        .collect()
}

fn makes_or_writes_frame(eval: &Eval<'_>, statement: &Stmt) -> bool {
    let writes = |target: &Expr| {
        let Expr::Subscript(subscript) = target else {
            return false;
        };
        let object = match &*subscript.value {
            Expr::Attribute(attribute)
                if sets::pandas::INDEXERS.contains(&attribute.attr.as_str()) =>
            {
                &*attribute.value
            }
            value => value,
        };
        object.is_name_expr() && is_frame(&eval.fact(object))
    };
    match statement {
        Stmt::Assign(assign) => match assign.targets.as_slice() {
            [Expr::Name(_)] => is_frame(&eval.fact(&assign.value)),
            [target] => writes(target),
            _ => false,
        },
        Stmt::AnnAssign(assign) => match (&*assign.target, &assign.value) {
            (Expr::Name(_), Some(value)) => {
                is_frame(&eval.annotated(&assign.annotation)) || is_frame(&eval.fact(value))
            }
            (target, _) => writes(target),
        },
        Stmt::AugAssign(assign) => writes(&assign.target),
        _ => false,
    }
}

fn takes_frames(eval: &Eval<'_>) -> bool {
    use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};

    #[derive(Default)]
    struct Found<'a> {
        functions: Vec<&'a ast::StmtFunctionDef>,
        calls: Vec<&'a ast::ExprCall>,
    }
    impl<'a> Visitor<'a> for Found<'a> {
        fn visit_stmt(&mut self, statement: &'a Stmt) {
            if let Stmt::FunctionDef(function) = statement {
                self.functions.push(function);
            }
            walk_stmt(self, statement);
        }

        fn visit_expr(&mut self, expr: &'a Expr) {
            if let Expr::Call(call) = expr {
                self.calls.push(call);
            }
            walk_expr(self, expr);
        }
    }
    let mut found = Found::default();
    found.visit_body(eval.module());
    let hinted = |function: &&ast::StmtFunctionDef| {
        (function.parameters.iter())
            .filter_map(AnyParameterRef::annotation)
            .any(|hint| is_frame(&eval.annotated(hint)))
    };
    let defined = |name: &str| found.functions.iter().any(|own| own.name.id == name);
    found.functions.iter().any(hinted)
        || found.calls.iter().any(|call| {
            let mut passed = (call.arguments.args.iter())
                .chain(call.arguments.keywords.iter().map(|keyword| &keyword.value));
            match &*call.func {
                Expr::Name(name) if defined(&name.id) => {
                    passed.any(|value| is_frame(&eval.fact(value)))
                }
                Expr::Attribute(function) if function.attr.as_str() == "pipe" => {
                    passed.any(|value| matches!(value, Expr::Name(name) if defined(&name.id)))
                }
                _ => false,
            }
        })
}
