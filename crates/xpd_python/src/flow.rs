//! Where the value of a name comes from, one step at a time.
//!
//! [`Semantics::reaching`] gives the definitions of a read. The functions here go on from there:
//! to the expression that a definition assigns, to the state before a write, and to the
//! definitions that another module exports.

use ruff_db::files::File;
use ruff_db::parsed::ParsedModuleRef;
use ruff_python_ast as ast;
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_text_size::{Ranged, TextRange};
use ty_module_resolver::{ModuleName, SearchPath, resolve_module};
use ty_python_core::definition::{Definition, DefinitionKind};
use ty_python_core::scope::NodeWithScopeKind;
use ty_python_core::{global_scope, semantic_index};

use crate::semantics::{Reaching, Semantics};

/// What a definition gives its name.
#[derive(Debug, Clone, Copy)]
pub enum Source<'ast> {
    /// `name = value`, `name: annotation = value` or `(name := value)`.
    Assigned {
        value: &'ast ast::Expr,
        annotation: Option<&'ast ast::Expr>,
    },
    /// `a, name = value`, with the place of the name in the targets.
    Element {
        value: &'ast ast::Expr,
        slot: usize,
    },
    Parameter {
        function: &'ast ast::StmtFunctionDef,
        parameter: &'ast ast::Parameter,
        /// The place among the parameters that a call fills by position. `None` for one that
        /// only a keyword fills, and for `*args` and `**kwargs`.
        position: Option<usize>,
        /// Whether the parameter is `*args` or `**kwargs`.
        variadic: bool,
    },
    Function(&'ast ast::StmtFunctionDef),
    Class(&'ast ast::StmtClassDef),
    TypeAlias(&'ast ast::StmtTypeAlias),
    Import,
    /// Anything else that binds a name, such as a loop, `with` or `except`.
    Other,
}

impl<'db> Semantics<'db> {
    /// The definitions that hold for `name` right before its statement runs. For a write, those
    /// are the definitions that the write replaces.
    pub fn before(&self, name: &ast::ExprName) -> Reaching<'db> {
        if name.ctx.is_load() {
            return self.reaching(name);
        }
        let db = self.model.db();
        let index = semantic_index(db, self.model.program_file());
        let Some(definition) = index.try_definition(db, name) else {
            return Reaching::default();
        };
        let scope = definition.file_scope(db);
        let definitions = index.use_def_map(db, scope);
        self.collect(index, scope, definitions.bindings_at_definition(definition))
    }

    /// What `definition`, which stands in this file, gives its name. `parsed` is
    /// [`Semantics::parsed`].
    pub fn source<'ast>(
        &self,
        definition: Definition<'db>,
        parsed: &'ast ParsedModuleRef,
    ) -> Source<'ast> {
        let db = self.model.db();
        match definition.kind(db) {
            DefinitionKind::Assignment(assignment) => {
                let value = assignment.value(parsed);
                match assignment.unpack() {
                    None => Source::Assigned {
                        value,
                        annotation: None,
                    },
                    Some(unpack) => {
                        let target = assignment.target(parsed).range();
                        slot_of(unpack.target(db, parsed), target)
                            .map_or(Source::Other, |slot| Source::Element { value, slot })
                    }
                }
            }
            DefinitionKind::AnnotatedAssignment(assignment) => match assignment.value(parsed) {
                Some(value) => Source::Assigned {
                    value,
                    annotation: Some(assignment.annotation(parsed)),
                },
                None => Source::Other,
            },
            DefinitionKind::NamedExpression(named) => Source::Assigned {
                value: &named.node(parsed).value,
                annotation: None,
            },
            DefinitionKind::Function(function) => Source::Function(function.node(parsed)),
            DefinitionKind::Class(class) => Source::Class(class.node(parsed)),
            DefinitionKind::TypeAlias(alias) => Source::TypeAlias(alias.node(parsed)),
            DefinitionKind::Import(_) | DefinitionKind::ImportFrom(_) => Source::Import,
            DefinitionKind::Parameter(_) => {
                let NodeWithScopeKind::Function(function) = definition.scope(db).node(db) else {
                    return Source::Other;
                };
                parameter(
                    function.node(parsed),
                    definition.full_range(db, parsed).range(),
                )
            }
            _ => Source::Other,
        }
    }

    /// The definition that the statement `function` makes.
    pub fn function_definition(&self, function: &ast::StmtFunctionDef) -> Option<Definition<'db>> {
        let db = self.model.db();
        semantic_index(db, self.model.program_file()).try_definition(db, function)
    }

    /// The definition that the statement `class` makes.
    pub fn class_definition(&self, class: &ast::StmtClassDef) -> Option<Definition<'db>> {
        let db = self.model.db();
        semantic_index(db, self.model.program_file()).try_definition(db, class)
    }

    /// The definition that the walrus `named` makes.
    pub fn named_definition(&self, named: &ast::ExprNamed) -> Option<Definition<'db>> {
        let db = self.model.db();
        semantic_index(db, self.model.program_file()).try_definition(db, named)
    }

    /// The definition that the import of `alias` makes. `None` for `*`.
    pub fn alias_definition(&self, alias: &ast::Alias) -> Option<Definition<'db>> {
        let db = self.model.db();
        semantic_index(db, self.model.program_file()).try_definition(db, alias)
    }

    /// The file of the project that defines the dotted path `name`, with the name that the file
    /// gives it. `None` for the standard library and for installed packages.
    pub fn first_party(&self, name: &str) -> Option<(File, String)> {
        let db = self.model.db();
        let (module, member) = name.rsplit_once('.')?;
        let importing = self.model.program_file().as_importing_file(db);
        let module = resolve_module(db, importing, &ModuleName::new(module)?)?;
        module
            .search_path(db)
            .is_some_and(SearchPath::is_first_party)
            .then(|| Some((module.file(db)?, member.to_owned())))?
    }

    /// Whether the file has a `class` statement.
    pub fn defines_class(&self) -> bool {
        self.any_statement(ast::Stmt::is_class_def_stmt)
    }

    /// Whether the file imports a module of the project.
    pub fn imports_first_party(&self) -> bool {
        self.any_statement(|statement| match statement {
            ast::Stmt::Import(import) => {
                (import.names.iter()).any(|alias| self.is_first_party(&alias.name))
            }
            ast::Stmt::ImportFrom(import) => {
                import.level > 0
                    || (import.module.as_ref()).is_some_and(|module| self.is_first_party(module))
            }
            _ => false,
        })
    }

    fn any_statement(&self, test: impl Fn(&ast::Stmt) -> bool) -> bool {
        struct Statements<F> {
            test: F,
            found: bool,
        }
        impl<'a, F: Fn(&ast::Stmt) -> bool> StatementVisitor<'a> for Statements<F> {
            fn visit_stmt(&mut self, statement: &'a ast::Stmt) {
                self.found = self.found || (self.test)(statement);
                if !self.found {
                    walk_stmt(self, statement);
                }
            }
        }
        let parsed = self.parsed();
        let mut statements = Statements { test, found: false };
        statements.visit_body(&parsed.syntax().body);
        statements.found
    }

    fn is_first_party(&self, module: &str) -> bool {
        let db = self.model.db();
        let importing = self.model.program_file().as_importing_file(db);
        ModuleName::new(module)
            .and_then(|name| resolve_module(db, importing, &name))
            .and_then(|module| module.search_path(db))
            .is_some_and(SearchPath::is_first_party)
    }

    /// The definitions of `name` that hold once this module has run.
    pub fn exported(&self, name: &str) -> Reaching<'db> {
        let db = self.model.db();
        let file = self.model.program_file();
        let index = semantic_index(db, file);
        let scope = global_scope(db, file).file_scope_id(db);
        let Some(symbol) = index.place_table(scope).symbol_id(name) else {
            return Reaching::default();
        };
        let definitions = index.use_def_map(db, scope);
        self.collect(
            index,
            scope,
            definitions.end_of_scope_symbol_bindings(symbol),
        )
    }
}

fn slot_of(targets: &ast::Expr, target: TextRange) -> Option<usize> {
    let elements = match targets {
        ast::Expr::Tuple(tuple) => &tuple.elts,
        ast::Expr::List(list) => &list.elts,
        _ => return None,
    };
    elements
        .iter()
        .take_while(|element| !element.is_starred_expr())
        .position(|element| element.range() == target)
}

fn parameter(function: &ast::StmtFunctionDef, place: TextRange) -> Source<'_> {
    let parameters = &function.parameters;
    let is_here = |parameter: &ast::Parameter| place.contains_range(parameter.name.range());
    let found = |parameter, position, variadic| Source::Parameter {
        function,
        parameter,
        position,
        variadic,
    };
    let by_position = parameters.posonlyargs.iter().chain(&parameters.args);
    let single = (by_position.enumerate())
        .map(|(position, declared)| (Some(position), declared))
        .chain((parameters.kwonlyargs.iter()).map(|declared| (None, declared)))
        .find(|(_, declared)| is_here(&declared.parameter));
    if let Some((position, declared)) = single {
        return found(&declared.parameter, position, false);
    }
    (parameters.vararg.iter().chain(&parameters.kwarg))
        .find(|declared| is_here(declared))
        .map_or(Source::Other, |parameter| found(parameter, None, true))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ruff_db::system::{SystemPath, TestSystem};
    use xpd_db::{Environment, OverlaySystem};

    use super::*;
    use crate::ProjectDatabase;

    fn project(files: &[(&str, &str)]) -> ProjectDatabase {
        let system = TestSystem::default();
        system
            .memory_file_system()
            .write_files_all(files.iter().copied())
            .unwrap();
        ProjectDatabase::new(
            OverlaySystem::new(Arc::new(system)),
            SystemPath::new("/app"),
            Environment::default(),
        )
        .unwrap()
    }

    fn describe(source: &str, name: &str) -> String {
        let db = project(&[("/app/main.py", source)]);
        let semantics = Semantics::new(&db, SystemPath::new("/app/main.py")).unwrap();
        let parsed = semantics.parsed();
        let reaching = semantics.exported(name);
        let text = |node: &dyn Ranged| source[node.range()].to_owned();
        let sources: Vec<_> = (reaching.definitions.iter())
            .map(|definition| match semantics.source(*definition, &parsed) {
                Source::Assigned { value, annotation } => format!(
                    "{}{}",
                    text(value),
                    annotation.map_or_else(String::new, |hint| format!(": {}", text(hint)))
                ),
                Source::Element { value, slot } => format!("{}[{slot}]", text(value)),
                Source::Function(_) => "def".to_owned(),
                Source::Class(_) => "class".to_owned(),
                Source::Import => "import".to_owned(),
                other => format!("{other:?}"),
            })
            .collect();
        sources.join(" | ")
    }

    #[test]
    fn a_definition_leads_to_what_it_assigns() {
        for (source, found) in [
            ("a = f(1)\n", "f(1)"),
            ("a: T = f(1)\n", "f(1): T"),
            ("b, a = f(1)\n", "f(1)[1]"),
            ("*b, a = f(1)\n", "Other"),
            ("(b, (a, c)) = f(1)\n", "Other"),
            ("if x:\n    a = 1\nelse:\n    a = 2\n", "1 | 2"),
            ("def a(): ...\n", "def"),
            ("import a\n", "import"),
            ("for a in b: ...\n", "Other"),
        ] {
            assert_eq!(describe(source, "a"), found, "{source}");
        }
    }

    #[test]
    fn a_parameter_knows_how_a_call_fills_it() {
        let source = "def f(a, /, b=1, *c, d, **e):\n    return a, b, c, d, e\n";
        let db = project(&[("/app/main.py", source)]);
        let semantics = Semantics::new(&db, SystemPath::new("/app/main.py")).unwrap();
        let parsed = semantics.parsed();
        let function = parsed.syntax().body[0].as_function_def_stmt().unwrap();
        let returned = function.body[0].as_return_stmt().unwrap();
        let names = &returned
            .value
            .as_ref()
            .unwrap()
            .as_tuple_expr()
            .unwrap()
            .elts;
        let filled: Vec<_> = (names.iter())
            .map(|name| {
                let reaching = semantics.reaching(name.as_name_expr().unwrap());
                match semantics.source(reaching.definitions[0], &parsed) {
                    Source::Parameter {
                        parameter,
                        position,
                        variadic,
                        ..
                    } => (parameter.name.as_str(), position, variadic),
                    other => panic!("{other:?}"),
                }
            })
            .collect();
        assert_eq!(
            filled,
            [
                ("a", Some(0), false),
                ("b", Some(1), false),
                ("c", None, true),
                ("d", None, false),
                ("e", None, true),
            ]
        );
    }

    #[test]
    fn a_write_sees_the_definitions_that_it_replaces() {
        let source = "a = 1\na = a + 1\n";
        let db = project(&[("/app/main.py", source)]);
        let semantics = Semantics::new(&db, SystemPath::new("/app/main.py")).unwrap();
        let parsed = semantics.parsed();
        let second = parsed.syntax().body[1].as_assign_stmt().unwrap();
        let before = semantics.before(second.targets[0].as_name_expr().unwrap());
        let [definition] = before.definitions.as_slice() else {
            panic!("{before:?}");
        };
        assert!(matches!(
            semantics.source(*definition, &parsed),
            Source::Assigned { value, .. } if source[value.range()] == *"1"
        ));
    }

    #[test]
    fn only_a_module_of_the_project_is_first_party() {
        let db = project(&[("/app/main.py", ""), ("/app/load.py", "def f(): ...\n")]);
        let semantics = Semantics::new(&db, SystemPath::new("/app/main.py")).unwrap();
        let (file, member) = semantics.first_party("load.f").unwrap();
        assert_eq!(file.path(&db).as_str(), "/app/load.py");
        assert_eq!(member, "f");
        assert!(semantics.first_party("os.getcwd").is_none());
        assert!(semantics.first_party("absent.f").is_none());
    }
}
