//! Questions about what the names and expressions of one Python file mean.
//!
//! No type of ty leaves this module except [`Definition`], which other crates may use as a key.

use std::collections::HashSet;
use std::fmt;

use ruff_db::files::{File, FileError, system_path_to_file};
use ruff_db::parsed::{ParsedModuleRef, parsed_module};
use ruff_db::system::SystemPath;
use ruff_python_ast as ast;
use ty_module_resolver::{ModuleName, file_to_module};
use ty_python_core::definition::{Definition, DefinitionKind, DefinitionState};
use ty_python_core::place::ScopedPlaceId;
use ty_python_core::scope::ScopeKind;
use ty_python_core::{
    BindingWithConstraintsIterator, EnclosingSnapshotResult, FileScopeId, PlaceExprRef,
    SemanticIndex, semantic_index,
};
use ty_python_semantic::types::{Type, TypeDefinition};
use ty_python_semantic::{HasType, SemanticModel};

use crate::Db;

/// An answer that keeps "I do not know" apart from "no".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution<T> {
    Known(T),
    /// Every path has an answer, and the answers differ.
    Ambiguous(Vec<T>),
    Unknown,
}

impl<T: PartialEq> Resolution<T> {
    /// Joins the answers of several paths. One path without an answer makes the whole unknown.
    fn join(answers: impl IntoIterator<Item = Option<T>>) -> Self {
        let mut distinct = Vec::new();
        for answer in answers {
            let Some(answer) = answer else {
                return Self::Unknown;
            };
            if !distinct.contains(&answer) {
                distinct.push(answer);
            }
        }
        match distinct.len() {
            0 => Self::Unknown,
            1 => Self::Known(distinct.remove(0)),
            _ => Self::Ambiguous(distinct),
        }
    }

    fn map<U>(self, change: impl Fn(T) -> U) -> Resolution<U> {
        match self {
            Self::Known(answer) => Resolution::Known(change(answer)),
            Self::Ambiguous(answers) => {
                Resolution::Ambiguous(answers.into_iter().map(change).collect())
            }
            Self::Unknown => Resolution::Unknown,
        }
    }
}

/// The dotted path of a symbol from its top module, such as `pandas.read_csv`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct QualifiedName(String);

impl QualifiedName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for QualifiedName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// The definitions that can give a name its value where the code reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reaching<'db> {
    pub definitions: Vec<Definition<'db>>,
    /// Whether some path reaches the read without any of the definitions.
    pub may_be_unbound: bool,
    /// Whether the definitions stand outside the function that holds the read, so that the
    /// function can run after any other code has changed what they bind.
    pub outside_function: bool,
}

/// Answers questions about one file. Every AST node passed in must come from [`Semantics::parsed`].
pub struct Semantics<'db> {
    pub(crate) model: SemanticModel<'db>,
}

impl<'db> Semantics<'db> {
    pub fn new(db: &'db dyn Db, path: &SystemPath) -> Result<Self, FileError> {
        Ok(Self::of(db, system_path_to_file(db, path)?))
    }

    /// Answers questions about `file`, which `db` has already read.
    pub fn of(db: &'db dyn Db, file: File) -> Self {
        Self {
            model: SemanticModel::new(db, db.program_file(file)),
        }
    }

    /// The syntax tree of the file.
    pub fn parsed(&self) -> ParsedModuleRef {
        parsed_module(self.model.db(), self.model.python_file()).load(self.model.db())
    }

    /// The definitions that can reach the read of `name`. A name that no scope of the file binds,
    /// such as a builtin, has none.
    pub fn reaching(&self, name: &ast::ExprName) -> Reaching<'db> {
        let db = self.model.db();
        let index = semantic_index(db, self.model.program_file());
        let Some(read) = index.expression_place_use(ast::ExprRef::from(name)) else {
            return Reaching::default();
        };
        let here = self.collect(
            index,
            read.scope,
            index
                .use_def_map(db, read.scope)
                .bindings_at_use(read.use_id),
        );
        let ScopedPlaceId::Symbol(symbol) = read.place else {
            return here;
        };
        let symbol = index.place_table(read.scope).symbol(symbol);
        let ends_here = symbol.is_local() && index.scope(read.scope).kind().is_function_like();
        if ends_here || !here.definitions.is_empty() {
            return here;
        }
        let mut outside_function = false;
        let mut inner = read.scope;
        for (scope, _) in index.visible_ancestor_scopes(read.scope).skip(1) {
            while inner != scope {
                outside_function |= index.scope(inner).kind() == ScopeKind::Function;
                let Some(parent) = index.parent_scope_id(inner) else {
                    break;
                };
                inner = parent;
            }
            if symbol.is_global() && !scope.is_global() {
                continue;
            }
            let table = index.place_table(scope);
            let Some(outer) = table.symbol_id(&name.id) else {
                continue;
            };
            if !table.symbol(outer).is_local() {
                continue;
            }
            let place = PlaceExprRef::Symbol(table.symbol(outer));
            if let EnclosingSnapshotResult::FoundBindings(bindings) =
                index.enclosing_snapshot(db, scope, place, read.scope)
            {
                return Reaching {
                    outside_function,
                    ..self.collect(index, scope, bindings)
                };
            }
            let definitions = index.use_def_map(db, scope);
            return Reaching {
                outside_function,
                may_be_unbound: definitions
                    .end_of_scope_symbol_bindings(outer)
                    .any(|binding| binding.binding.definition().is_none()),
                ..self.collect(index, scope, definitions.reachable_symbol_bindings(outer))
            };
        }
        here
    }

    /// The dotted path that `expr` names. `p.read_csv` is `pandas.read_csv` when every definition
    /// of `p` that reaches the expression is `import pandas as p`. It does not follow
    /// assignments or star imports.
    pub fn qualified_name(&self, expr: &ast::Expr) -> Resolution<QualifiedName> {
        match expr {
            ast::Expr::Name(name) => {
                let reaching = self.reaching(name);
                if reaching.may_be_unbound {
                    return Resolution::Unknown;
                }
                Resolution::join(
                    reaching
                        .definitions
                        .into_iter()
                        .map(|definition| self.defined_name(definition)),
                )
            }
            ast::Expr::Attribute(attribute) => self
                .qualified_name(&attribute.value)
                .map(|value| QualifiedName(format!("{value}.{}", attribute.attr))),
            _ => Resolution::Unknown,
        }
    }

    /// The class that the value of `expr` is an instance of, by the type that ty infers.
    pub fn class_of(&self, expr: &ast::Expr) -> Resolution<QualifiedName> {
        self.join_types(expr, |ty| self.global_name(self.instance_class(ty)?))
    }

    /// The definition of the class that the value of `expr` is an instance of.
    pub fn class_definition_of(&self, expr: &ast::Expr) -> Resolution<Definition<'db>> {
        self.join_types(expr, |ty| self.instance_class(ty))
    }

    fn instance_class(&self, ty: Type<'db>) -> Option<Definition<'db>> {
        match ty {
            Type::NominalInstance(_) | Type::LiteralValue(_) | Type::ProtocolInstance(_) => {
                match self.definition_of(ty)? {
                    TypeDefinition::StaticClass(class) => Some(class),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The function or class that `call` calls, in whichever file defines it.
    pub fn callee(&self, call: &ast::ExprCall) -> Resolution<Definition<'db>> {
        self.join_types(&call.func, |ty| match ty {
            Type::FunctionLiteral(_)
            | Type::BoundMethod(_)
            | Type::ClassLiteral(_)
            | Type::GenericAlias(_) => match self.definition_of(ty)? {
                TypeDefinition::Function(target) | TypeDefinition::StaticClass(target) => {
                    Some(target)
                }
                _ => None,
            },
            _ => None,
        })
    }

    fn join_types<T: PartialEq>(
        &self,
        expr: &ast::Expr,
        answer: impl Fn(Type<'db>) -> Option<T>,
    ) -> Resolution<T> {
        let Some(ty) = expr.inferred_type(&self.model) else {
            return Resolution::Unknown;
        };
        match ty {
            Type::Union(union) => {
                Resolution::join(union.elements(self.model.db()).iter().copied().map(answer))
            }
            ty => Resolution::join([answer(ty)]),
        }
    }

    fn definition_of(&self, ty: Type<'db>) -> Option<TypeDefinition<'db>> {
        ty.definition(self.model.db(), &self.model.program_environment())
    }

    /// Reads `bindings` of `scope`, and follows the stand-ins that ty records for loops and for
    /// writes from nested scopes to the definitions behind them.
    pub(crate) fn collect(
        &self,
        index: &SemanticIndex<'db>,
        scope: FileScopeId,
        bindings: BindingWithConstraintsIterator<'_, 'db>,
    ) -> Reaching<'db> {
        let db = self.model.db();
        let mut found = Reaching::default();
        let mut seen = HashSet::new();
        let mut pending: Vec<_> = bindings.map(|binding| binding.binding).collect();
        pending.reverse();
        while let Some(state) = pending.pop() {
            let DefinitionState::Defined(definition) = state else {
                found.may_be_unbound = true;
                continue;
            };
            if !seen.insert(definition) {
                continue;
            }
            match definition.kind(db) {
                DefinitionKind::LoopHeader(header) => {
                    let definitions = index.use_def_map(db, definition.file_scope(db));
                    pending.extend(
                        definitions
                            .loop_header(header.loop_header_id())
                            .bindings_for_place(header.place())
                            .map(|binding| definitions.definition(binding.binding())),
                    );
                }
                DefinitionKind::NestedBindings(nested) => pending.extend(
                    nested
                        .visible_binding_sources(db, index, scope)
                        .flatten()
                        .map(|binding| binding.binding)
                        .filter(|state| state.definition().is_some()),
                ),
                _ => found.definitions.push(definition),
            }
        }
        found
    }

    /// The dotted path that `definition` binds its name to: what an import names, or a function or
    /// a class at the top of its module.
    pub fn defined_name(&self, definition: Definition<'db>) -> Option<QualifiedName> {
        let db = self.model.db();
        let module = self.parsed();
        match definition.kind(db) {
            DefinitionKind::Import(import) => {
                let alias = import.alias(&module);
                let path = alias.name.as_str();
                Some(QualifiedName(
                    match alias.asname {
                        Some(_) => path,
                        None => path.split('.').next().unwrap_or(path),
                    }
                    .to_owned(),
                ))
            }
            DefinitionKind::ImportFrom(import) => {
                let importing = self.model.program_file().as_importing_file(db);
                let source =
                    ModuleName::from_import_statement(db, importing, import.import(&module))
                        .ok()?;
                let member = &import.alias(&module).name;
                Some(QualifiedName(format!("{source}.{member}")))
            }
            DefinitionKind::Function(_) | DefinitionKind::Class(_) => self.global_name(definition),
            _ => None,
        }
    }

    /// The dotted path of a definition at the top level of its module.
    fn global_name(&self, definition: Definition<'db>) -> Option<QualifiedName> {
        let db = self.model.db();
        if !definition.file_scope(db).is_global() {
            return None;
        }
        let module = file_to_module(db, definition.program_file(db).resolver_file(db))?;
        Some(QualifiedName(format!(
            "{}.{}",
            module.name(db),
            definition.name(db)?
        )))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ruff_db::system::TestSystem;
    use xpd_db::{Environment, OverlaySystem};

    use super::*;
    use crate::ProjectDatabase;

    const PACKAGES: &str = "/venv/site-packages";
    const PANDAS: (&str, &str) = (
        "/venv/site-packages/pandas/__init__.py",
        "from pandas.core import DataFrame, read_csv\n",
    );
    const PANDAS_CORE: (&str, &str) = (
        "/venv/site-packages/pandas/core.py",
        "class DataFrame:\n    def head(self) -> 'DataFrame': ...\n\ndef read_csv(path: str) -> DataFrame: ...\n",
    );

    fn project(files: &[(&str, &str)]) -> ProjectDatabase {
        let system = TestSystem::default();
        system
            .memory_file_system()
            .write_files_all([PANDAS, PANDAS_CORE].iter().chain(files).copied())
            .unwrap();
        let environment = Environment {
            site_packages: vec![PACKAGES.into()],
            ..Environment::default()
        };
        ProjectDatabase::new(
            OverlaySystem::new(Arc::new(system)),
            SystemPath::new("/app"),
            environment,
        )
        .unwrap()
    }

    /// Asks `question` about the expression of the last statement of `path`, which may be nested in
    /// functions, classes and loops.
    fn ask<T>(
        db: &ProjectDatabase,
        path: &str,
        question: impl FnOnce(&Semantics<'_>, &ast::Expr) -> T,
    ) -> T {
        let semantics = Semantics::new(db, SystemPath::new(path)).unwrap();
        let parsed = semantics.parsed();
        let mut body = &parsed.syntax().body;
        loop {
            body = match body.last().unwrap() {
                ast::Stmt::Expr(statement) => return question(&semantics, &statement.value),
                ast::Stmt::FunctionDef(function) => &function.body,
                ast::Stmt::ClassDef(class) => &class.body,
                ast::Stmt::For(statement) => &statement.body,
                other => panic!("no expression at the end of {other:?}"),
            };
        }
    }

    fn qualified(source: &str) -> Resolution<String> {
        let db = project(&[("/app/main.py", source)]);
        ask(&db, "/app/main.py", |semantics, expr| {
            semantics
                .qualified_name(expr)
                .map(|name| name.as_str().to_owned())
        })
    }

    fn known(name: &str) -> Resolution<String> {
        Resolution::Known(name.to_owned())
    }

    #[test]
    fn imports_and_aliases_give_the_full_path() {
        for (source, name) in [
            ("import pandas as p\np.read_csv\n", "pandas.read_csv"),
            ("from pandas import read_csv as r\nr\n", "pandas.read_csv"),
            ("import os.path\nos.path.join\n", "os.path.join"),
            ("import os.path as q\nq.join\n", "os.path.join"),
            ("def f(): ...\nf\n", "main.f"),
        ] {
            assert_eq!(qualified(source), known(name), "{source}");
        }
    }

    #[test]
    fn relative_imports_give_the_full_path() {
        let source = "from ..util import f\nf\n";
        let db = project(&[
            ("/app/pkg/__init__.py", ""),
            ("/app/pkg/sub/__init__.py", ""),
            ("/app/pkg/sub/main.py", source),
        ]);
        ask(&db, "/app/pkg/sub/main.py", |semantics, expr| {
            assert_eq!(
                semantics.qualified_name(expr),
                Resolution::Known(QualifiedName("pkg.util.f".to_owned()))
            );
        });
    }

    #[test]
    fn a_name_resolves_through_the_scopes_around_it() {
        for source in [
            "import pandas as p\ndef f():\n    p.read_csv\n",
            "def f():\n    p.read_csv\nimport pandas as p\ndef g():\n    p.read_csv\n",
            "import pandas as p\nclass A:\n    p = 1\n    def f(self):\n        p.read_csv\n",
            "import pandas as p\ndef f():\n    p = 1\n    def g():\n        global p\n        p.read_csv\n",
            "import pandas as p\nfor x in y:\n    p.read_csv\n",
        ] {
            assert_eq!(qualified(source), known("pandas.read_csv"), "{source}");
        }
    }

    #[test]
    fn paths_that_disagree_do_not_give_one_name() {
        assert_eq!(
            qualified("if x:\n    import pandas as p\nelse:\n    import polars as p\np.read_csv\n"),
            Resolution::Ambiguous(vec![
                "pandas.read_csv".to_owned(),
                "polars.read_csv".to_owned()
            ])
        );
        for source in [
            "import pandas as p\np = 1\np.read_csv\n",
            "import pandas as p\nif x:\n    p = 1\np.read_csv\n",
            "if x:\n    import pandas as p\np.read_csv\n",
            "import pandas as p\ndef f(p):\n    p.read_csv\n",
            "import pandas as p\ndef f():\n    p.read_csv\n    p = 1\n    p.read_csv\n",
            "import pandas as p\nfor x in y:\n    p.read_csv\n    p = x\n    p.read_csv\n",
            "import pandas as p\ndef f():\n    global p\n    p = 1\ndef g():\n    p.read_csv\n",
            "from pandas import *\nread_csv\n",
            "len\n",
            "f().x\n",
        ] {
            assert_eq!(qualified(source), Resolution::Unknown, "{source}");
        }
    }

    #[test]
    fn a_loop_body_sees_what_an_earlier_pass_bound() {
        let db = project(&[(
            "/app/main.py",
            "import pandas as p\nfor x in y:\n    if x:\n        p = x\n    p\n",
        )]);
        ask(&db, "/app/main.py", |semantics, expr| {
            let reaching = semantics.reaching(expr.as_name_expr().unwrap());
            assert_eq!(reaching.definitions.len(), 2);
            assert!(!reaching.may_be_unbound);
        });
    }

    #[test]
    fn classes_and_callees_resolve_in_other_files() {
        let db = project(&[
            (
                "/app/load.py",
                "import pandas as p\n\ndef load(path) -> p.DataFrame:\n    return p.read_csv(path)\n",
            ),
            ("/app/main.py", "from load import load\nload('x').head()\n"),
        ]);
        ask(&db, "/app/main.py", |semantics, expr| {
            assert_eq!(
                semantics.class_of(expr),
                Resolution::Known(QualifiedName("pandas.core.DataFrame".to_owned()))
            );
            let head = expr.as_call_expr().unwrap();
            let load = head.func.as_attribute_expr().unwrap().value.as_call_expr();
            for (call, name, path) in [
                (head, "head", "/venv/site-packages/pandas/core.py"),
                (load.unwrap(), "load", "/app/load.py"),
            ] {
                let Resolution::Known(target) = semantics.callee(call) else {
                    panic!("{name} has no single callee");
                };
                assert_eq!(target.name(&db).as_deref(), Some(name));
                assert_eq!(target.file(&db).path(&db).as_str(), path);
            }
        });
    }

    #[test]
    fn classes_of_builtin_values_and_unions_resolve() {
        for (source, class) in [
            ("1\n", known("builtins.int")),
            ("[1]\n", known("builtins.list")),
            (
                "def f(x: int | str):\n    x\n",
                Resolution::Ambiguous(vec!["builtins.int".to_owned(), "builtins.str".to_owned()]),
            ),
            ("def f(x):\n    x\n", Resolution::Unknown),
            ("int\n", Resolution::Unknown),
        ] {
            let db = project(&[("/app/main.py", source)]);
            let found = ask(&db, "/app/main.py", |semantics, expr| {
                semantics.class_of(expr).map(|name| name.to_string())
            });
            assert_eq!(found, class, "{source}");
        }
    }

    #[test]
    fn unsaved_text_in_another_file_changes_the_answer() {
        let mut db = project(&[
            ("/app/load.py", "def load() -> int: ...\n"),
            ("/app/main.py", "from load import load\nload()\n"),
        ]);
        let class = |db: &ProjectDatabase| {
            ask(db, "/app/main.py", |semantics, expr| {
                semantics.class_of(expr).map(|name| name.to_string())
            })
        };
        assert_eq!(class(&db), known("builtins.int"));
        let load = SystemPath::new("/app/load.py");
        db.set_text(load, Some("def load() -> str: ...\n")).unwrap();
        assert_eq!(class(&db), known("builtins.str"));
        db.set_text(load, None).unwrap();
        assert_eq!(class(&db), known("builtins.int"));
    }
}
