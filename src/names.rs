//! What a variable of a Python file holds at one place, as far as the file itself proves it.
//!
//! ast-grep matches the shape of code and does not follow a name to its value. A rule about a
//! method, such as `fig.update_xaxes(...)`, must know that `fig` is a plotly figure. This module
//! follows the name back to the nearest earlier assignment, and from a parameter out to the
//! calls of its function.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use ast_grep_core::matcher::MatcherExt;
use ast_grep_core::meta_var::MetaVariable;
use ast_grep_core::tree_sitter::StrDoc;
use ast_grep_core::{Matcher, NodeMatch};
use ast_grep_language::SupportLang;

use crate::syntax::{Node, Root};

/// A shape of code that a pack's manifest or rule metadata names, as an ast-grep rule.
pub(crate) type Shape = ast_grep_config::Rule;

/// Identifier occurrences and import statements in one parsed source snapshot.
#[derive(Default)]
pub(crate) struct FileIndex<'t> {
    identifiers: HashMap<&'t str, Vec<Node<'t>>>,
    pub(crate) import_nodes: Vec<Node<'t>>,
    pub(crate) wildcard: bool,
}

impl<'t> FileIndex<'t> {
    pub(crate) fn new(root: &'t Root) -> Self {
        let mut index = Self::default();
        for node in root.root().dfs() {
            match node.kind().as_ref() {
                "identifier" => index
                    .identifiers
                    .entry(&root.source()[node.range()])
                    .or_default()
                    .push(node),
                "wildcard_import" => index.wildcard = true,
                "import_statement" | "aliased_import" | "import_from_statement" => {
                    index.import_nodes.push(node);
                }
                _ => {}
            }
        }
        index
    }

    pub(crate) fn occurrences(&self, name: &str) -> &[Node<'t>] {
        self.identifiers.get(name).map_or(&[], Vec::as_slice)
    }
}

/// A pack's library as one file uses it, which a value proof starts from.
#[derive(Clone, Copy)]
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
pub(crate) struct Library<'p, 't> {
    pub(crate) index: &'p FileIndex<'t>,
    /// The name the library is imported by.
    pub(crate) module: &'p str,
    /// The expression that stands for the library's module in this file. `None` in a file
    /// without the pack's `alsoOn` setting.
    pub(crate) stand_in: Option<&'p Shape>,
}

/// What gives a name its value at the place of one use.
pub(crate) struct Origin<'t> {
    /// The annotation that the binding gives the name, as in `fig: go.Figure`.
    pub(crate) annotation: Option<Node<'t>>,
    pub(crate) binding: Binding<'t>,
}

/// The statement or the parameter that binds a name.
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
pub(crate) enum Binding<'t> {
    /// The nearest earlier statement that binds the name is `name = value`. The value is `None`
    /// for `name: T`, which declares the name and assigns nothing.
    Assigned(Option<Node<'t>>),
    /// The name is a parameter of the function around the use, and nothing binds it between the
    /// start of the function and the use.
    Parameter(Parameter<'t>),
}

/// One parameter of a `def`.
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
pub(crate) struct Parameter<'t> {
    function: Node<'t>,
    name: String,
    /// The place of the parameter among those a call fills by position, from 0. `None` for a
    /// parameter that only a keyword fills.
    position: Option<usize>,
}

/// Whether the variable at `usage` holds what `proof` matches, by every value the file shows
/// reaching it.
///
/// A value reaches a variable through its nearest earlier assignment, through another variable
/// assigned to it, or, for a parameter, through the argument of each call of its function. An
/// annotation that `proof` matches, as in `fig: go.Figure`, stands for the value. The variable
/// is proven when `proof` matches each of them, its constructor or type is bound to an import
/// of `library`, and there is at least one.
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
pub(crate) fn holds<M: Matcher>(usage: &Node<'_>, proof: &M, library: Library<'_, '_>) -> bool {
    let mut proven = false;
    let mut followed = HashSet::new();
    let mut open = vec![usage.clone()];
    while let Some(value) = open.pop() {
        if matches(&value, proof, library) {
            proven = true;
            continue;
        }
        if value.kind() != "identifier" {
            return false;
        }
        if !followed.insert(value.node_id()) {
            continue;
        }
        let Some(origin) = origin(&value) else {
            return false;
        };
        if origin
            .annotation
            .is_some_and(|annotation| matches(&annotation, proof, library))
        {
            proven = true;
            continue;
        }
        let values = match origin.binding {
            Binding::Assigned(value) => value.map(|value| vec![value]),
            Binding::Parameter(parameter) => passed(&parameter),
        };
        let Some(values) = values else {
            return false;
        };
        open.extend(values);
    }
    proven
}

/// Matches a value only when the imports captured by the shape still bind its aliases.
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
fn matches<M: Matcher>(value: &Node<'_>, proof: &M, library: Library<'_, '_>) -> bool {
    proof
        .match_node(value.clone())
        .is_some_and(|found| imports_match(&found, value) && library_value(value, library))
}

/// The constructor or annotation must start at a name currently imported from this library, or
/// at the expression that stands for its module in this file. Follow method chains to their
/// constructor, without treating data arguments as imports.
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
fn library_value(value: &Node<'_>, library: Library<'_, '_>) -> bool {
    if (library.stand_in).is_some_and(|stand_in| stand_in.match_node(value.clone()).is_some()) {
        return true;
    }
    match &*value.kind() {
        "call" => value
            .field("function")
            .is_some_and(|function| library_value(&function, library)),
        "attribute" => value
            .field("object")
            .is_some_and(|object| library_value(&object, library)),
        "type" => value
            .named_children()
            .next()
            .is_some_and(|child| library_value(&child, library)),
        "identifier" => library
            .index
            .occurrences(&value.text())
            .iter()
            .any(|bound| {
                import_binding(bound).is_some_and(|module| {
                    (module == library.module
                        || module
                            .strip_prefix(library.module)
                            .is_some_and(|tail| tail.starts_with('.')))
                        && imported_at(value, bound)
                })
            }),
        _ => false,
    }
}

/// The names of one file that imports of one library bind, found once for the many uses that a
/// proof asks about.
pub(crate) struct LibraryNames<'t> {
    /// The name the library is imported by.
    module: &'static str,
    known: RefCell<HashMap<String, Rc<Bound<'t>>>>,
}

/// How a file binds one name.
enum Bound<'t> {
    /// One import of the library at the top of the module binds the name, and nothing else in
    /// the file does. The import statement ends at this byte.
    OnlyImport(usize),
    /// The identifiers that imports of the library bind to the name, in a file that binds the
    /// name in other places too. Whether one of them reaches a use depends on the place.
    Imports(Vec<Node<'t>>),
}

impl<'t> LibraryNames<'t> {
    pub(crate) fn new(module: &'static str) -> Self {
        Self {
            module,
            known: RefCell::new(HashMap::new()),
        }
    }

    /// Whether the name at `usage`, an identifier, is bound there to the library's module or
    /// to something imported from it. The answer is the one [`library_value`] gives for the
    /// identifier.
    pub(crate) fn binds(&self, usage: &Node<'t>) -> bool {
        let name = usage.text();
        let known = self.known.borrow().get(&*name).cloned();
        let bound = known.unwrap_or_else(|| {
            let bound = Rc::new(self.bound(usage, &name));
            let mut known = self.known.borrow_mut();
            Rc::clone(known.entry(name.into_owned()).or_insert(bound))
        });
        match &*bound {
            Bound::OnlyImport(end) => *end <= usage.range().start,
            Bound::Imports(imports) => imports.iter().any(|import| imported_at(usage, import)),
        }
    }

    /// How the file of `usage` binds `name`.
    fn bound(&self, usage: &Node<'t>, name: &str) -> Bound<'t> {
        let from_library = |bound: &Node<'t>| {
            import_binding(bound).is_some_and(|module| {
                module == self.module
                    || module
                        .strip_prefix(self.module)
                        .is_some_and(|tail| tail.starts_with('.'))
            })
        };
        let binders: Vec<Node<'t>> = usage
            .root()
            .root()
            .dfs()
            .filter(|node| is_identifier_named(node, name))
            .filter(|node| is_bound(node) || is_parameter_name(node))
            .collect();
        if let [only] = binders.as_slice()
            && from_library(only)
            && let Some(statement) = statement_around(only.clone())
            && statement.parent().is_some_and(|top| top.kind() == "module")
        {
            return Bound::OnlyImport(statement.range().end);
        }
        Bound::Imports(binders.into_iter().filter(from_library).collect())
    }
}

pub(crate) fn is_identifier_named(node: &Node<'_>, name: &str) -> bool {
    node.kind() == "identifier" && node.text() == name
}

/// Whether the identifier is the name of a parameter of a `def`, as `frame` is in
/// `def f(frame: pd.DataFrame, *rest, **options)`, and `rest` and `options` are.
pub(crate) fn is_parameter_name(identifier: &Node<'_>) -> bool {
    let Some(parent) = identifier.parent() else {
        return false;
    };
    let in_parameters = |node: &Node<'_>| {
        node.parent()
            .is_some_and(|around| around.kind() == "parameters")
    };
    match &*parent.kind() {
        "parameters" => true,
        "default_parameter" | "typed_default_parameter" => field_is(&parent, "name", identifier),
        "typed_parameter" => {
            (parent.child(0)).is_some_and(|first| first.node_id() == identifier.node_id())
        }
        "list_splat_pattern" | "dictionary_splat_pattern" => {
            in_parameters(&parent)
                || parent
                    .parent()
                    .is_some_and(|typed| typed.kind() == "typed_parameter" && in_parameters(&typed))
        }
        _ => false,
    }
}

/// The module or member an import binds to this identifier, including `from` imports.
pub(crate) fn import_binding(bound: &Node<'_>) -> Option<String> {
    let item = bound.parent()?;
    let (name, import, aliased) = match &*item.kind() {
        "aliased_import" if field_is(&item, "alias", bound) => {
            (item.field("name")?, item.parent()?, true)
        }
        "dotted_name" if item.child(0)?.node_id() == bound.node_id() => {
            (item.clone(), item.parent()?, false)
        }
        _ => return None,
    };
    match &*import.kind() {
        "import_statement" => Some(if aliased {
            name.text().into_owned()
        } else {
            bound.text().into_owned()
        }),
        "import_from_statement" if !field_is(&import, "module_name", &name) => Some(format!(
            "{}.{}",
            import.field("module_name")?.text(),
            name.text()
        )),
        _ => None,
    }
}

/// Checks the import aliases a syntactic match used, at their references in `context`.
/// ast-grep unifies repeated captures by text, so the capture can point at the import rather
/// than the reference. Both must refer to the same binding, not merely spell the same name.
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
pub(crate) fn imports_match(
    found: &NodeMatch<'_, StrDoc<SupportLang>>,
    context: &Node<'_>,
) -> bool {
    let env = found.get_env();
    env.get_matched_variables().all(|variable| {
        let MetaVariable::Capture(name, _) = variable else {
            return true;
        };
        let Some(alias) = env.get_match(&name) else {
            return true;
        };
        let Some(import) = alias.parent().filter(|p| p.kind() == "aliased_import") else {
            return true;
        };
        if !field_is(&import, "alias", alias) {
            return true;
        }
        context
            .dfs()
            .filter(|node| {
                node.kind() == "identifier"
                    && node.text() == alias.text()
                    && !is_bound(node)
                    && !node.parent().is_some_and(|parent| {
                        (parent.kind() == "attribute" && field_is(&parent, "attribute", node))
                            || (parent.kind() == "keyword_argument"
                                && field_is(&parent, "name", node))
                            || (parent.kind() == "dotted_name"
                                && parent.parent().is_some_and(|grand| {
                                    matches!(
                                        &*grand.kind(),
                                        "aliased_import"
                                            | "import_statement"
                                            | "import_from_statement"
                                    )
                                }))
                    })
            })
            .all(|usage| imported_at(&usage, alias))
    })
}

/// Whether an alias still comes from this import at a reference. Uncertain control flow ends
/// the proof. Function locals shadow outer names throughout their scope, even before a write.
pub(crate) fn imported_at(usage: &Node<'_>, alias: &Node<'_>) -> bool {
    let name = usage.text();
    let Some(mut statement) = statement_around(usage.clone()) else {
        return false;
    };
    loop {
        if scope_binds(&statement, &name) {
            return false;
        }
        if let Some(binder) = statement
            .prev_all()
            .find(|earlier| scope_binds(earlier, &name))
        {
            return matches!(
                &*binder.kind(),
                "import_statement" | "import_from_statement"
            ) && binder
                .dfs()
                .filter(|node| node.kind() == "identifier" && node.text() == name && is_bound(node))
                .last()
                .is_some_and(|bound| {
                    import_binding(&bound)
                        .zip(import_binding(alias))
                        .is_some_and(|(actual, expected)| actual == expected)
                });
        }
        let Some(owner) = statement.parent().and_then(|parent| parent.parent()) else {
            return false;
        };
        if owner.kind() == "function_definition"
            && (parameter(&owner, &name).is_some()
                || owner.field("parameters").is_some_and(|parameters| {
                    parameters
                        .dfs()
                        .filter(|node| {
                            matches!(
                                &*node.kind(),
                                "list_splat_pattern" | "dictionary_splat_pattern"
                            )
                        })
                        .any(|node| {
                            node.named_children()
                                .any(|bound| bound.kind() == "identifier" && bound.text() == name)
                        })
                })
                || owner
                    .field("body")
                    .is_some_and(|body| scope_binds(&body, &name)))
        {
            return false;
        }
        let Some(outer) = statement_around(owner) else {
            return false;
        };
        if statement
            .ancestors()
            .any(|node| node.kind() == "function_definition")
            && outer.next_all().any(|later| scope_binds(&later, &name))
        {
            return false;
        }
        statement = outer;
    }
}

/// Bindings visible to the surrounding scope, excluding the bodies of nested definitions.
fn scope_binds(node: &Node<'_>, name: &str) -> bool {
    if matches!(&*node.kind(), "function_definition" | "class_definition") {
        return node.field("name").is_some_and(|bound| bound.text() == name)
            || node
                .named_children()
                .filter(|child| child.kind() != "block")
                .any(|child| scope_binds(&child, name));
    }
    (node.kind() == "identifier" && node.text() == name && is_bound(node))
        || node.named_children().any(|child| scope_binds(&child, name))
}

/// What gives the name at `usage` its value there. `None` when something other than a plain
/// assignment or a parameter binds the name on the way back, such as a loop or an import, and
/// when nothing in the function or the module binds it before the use.
///
/// The search walks back through the statements before the use, then through those before each
/// statement that holds it, and stops at the start of the function. A statement that holds the
/// use and binds the name anywhere inside ends the search, because a loop can run the binding
/// before the use.
pub(crate) fn origin<'t>(usage: &Node<'t>) -> Option<Origin<'t>> {
    let name = usage.text();
    let statement = statement_around(usage.clone())?;
    if binds(&statement, &name) {
        return None;
    }
    origin_before(&statement, &name)
}

/// What gives `name` its value when `statement` starts to run. The statement itself may bind
/// the name, as `df = df.dropna()` does, because it reads the name first. `None` in the cases
/// where [`origin`] gives `None`.
fn origin_before<'t>(statement: &Node<'t>, name: &str) -> Option<Origin<'t>> {
    origin_from(statement, name, |statement| {
        statement.prev_all().find(|earlier| binds(earlier, name))
    })
}

/// [`origin_before`], with `nearest` giving the nearest statement before a statement, in the
/// same block, that binds the name.
fn origin_from<'t>(
    statement: &Node<'t>,
    name: &str,
    nearest: impl Fn(&Node<'t>) -> Option<Node<'t>>,
) -> Option<Origin<'t>> {
    let mut statement = statement.clone();
    loop {
        if let Some(binder) = nearest(&statement) {
            return assigned(&binder, name);
        }
        let owner = statement.parent()?.parent()?;
        if owner.kind() == "function_definition" {
            return parameter(&owner, name);
        }
        statement = statement_around(owner)?;
        if binds(&statement, name) {
            return None;
        }
    }
}

/// The statements of each block of one file that bind each name, found once for the many
/// statements that a proof asks about. [`origin_before`] walks back through a block for each.
#[derive(Default)]
pub(crate) struct Binders<'t> {
    /// What the statements of a block bind, by the block's node.
    known: RefCell<HashMap<usize, Rc<BlockBinders<'t>>>>,
}

/// The statements of one block that bind each name, in their order.
type BlockBinders<'t> = HashMap<String, Vec<Node<'t>>>;

impl<'t> Binders<'t> {
    /// What gives `name` its value when `statement` starts to run, as [`origin_before`] finds
    /// it.
    pub(crate) fn origin_before(&self, statement: &Node<'t>, name: &str) -> Option<Origin<'t>> {
        origin_from(statement, name, |statement| self.nearest(statement, name))
    }

    /// The nearest statement before `statement`, in the same block, that binds `name`.
    fn nearest(&self, statement: &Node<'t>, name: &str) -> Option<Node<'t>> {
        let block = statement.parent()?;
        let known = self.known.borrow().get(&block.node_id()).cloned();
        let binders = known.unwrap_or_else(|| {
            let binders = Rc::new(block_binders(&block));
            Rc::clone(
                (self.known.borrow_mut())
                    .entry(block.node_id())
                    .or_insert(binders),
            )
        });
        let start = statement.range().start;
        (binders.get(name)?.iter().rev())
            .find(|binder| binder.range().start < start)
            .cloned()
    }
}

/// Each name that a statement of `block` binds, with the statements that bind it. A statement
/// is listed for a name when [`binds`] holds for the two.
fn block_binders<'t>(block: &Node<'t>) -> BlockBinders<'t> {
    let mut binders = BlockBinders::new();
    for statement in block.children() {
        let bound: HashSet<String> = (statement.dfs())
            .filter(|node| node.kind() == "identifier" && is_bound(node))
            .map(|node| node.text().into_owned())
            .collect();
        for name in bound {
            binders.entry(name).or_default().push(statement.clone());
        }
    }
    binders
}

/// `node` itself or the node around it that is a statement of a block or of the module.
pub(crate) fn statement_around(mut node: Node<'_>) -> Option<Node<'_>> {
    loop {
        let parent = node.parent()?;
        if matches!(&*parent.kind(), "block" | "module") {
            return Some(node);
        }
        node = parent;
    }
}

/// Whether `statement`, or anything inside it, binds `name`.
fn binds(statement: &Node<'_>, name: &str) -> bool {
    statement.text().contains(name)
        && statement
            .dfs()
            .any(|node| node.kind() == "identifier" && node.text() == name && is_bound(&node))
}

/// Whether the identifier stands where Python binds a name: a target of an assignment, of a
/// loop or of `as`, a name an import, a `def` or a `class` makes, a parameter of a lambda, a
/// capture of a `case`, or a name of `global`, `nonlocal` or `del`. A parameter of a `def` is
/// not counted, because it belongs to the function and not to the code around it.
pub(crate) fn is_bound(identifier: &Node<'_>) -> bool {
    let mut target = identifier.clone();
    let parent = loop {
        let Some(parent) = target.parent() else {
            return false;
        };
        let holds_targets = matches!(
            &*parent.kind(),
            "pattern_list"
                | "tuple_pattern"
                | "list_pattern"
                | "list_splat_pattern"
                | "dictionary_splat_pattern"
        );
        if !holds_targets {
            break parent;
        }
        target = parent;
    };
    let directly = match &*parent.kind() {
        "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
            field_is(&parent, "left", &target)
        }
        "named_expression" | "function_definition" | "class_definition" => {
            field_is(&parent, "name", &target)
        }
        "aliased_import" => field_is(&parent, "alias", &target),
        "global_statement" | "nonlocal_statement" | "delete_statement" | "lambda_parameters" => {
            true
        }
        "default_parameter" => {
            field_is(&parent, "name", &target)
                && parent
                    .parent()
                    .is_some_and(|p| p.kind() == "lambda_parameters")
        }
        "expression_list" => parent
            .parent()
            .is_some_and(|p| p.kind() == "delete_statement"),
        "dotted_name" => {
            parent
                .child(0)
                .is_some_and(|first| first.node_id() == target.node_id())
                && parent.parent().is_some_and(|import| {
                    matches!(
                        &*import.kind(),
                        "import_statement" | "import_from_statement"
                    ) && !field_is(&import, "module_name", &parent)
                })
        }
        _ => false,
    };
    directly
        || identifier
            .ancestors()
            .take_while(|around| !matches!(&*around.kind(), "block" | "module"))
            .any(|around| matches!(&*around.kind(), "as_pattern_target" | "case_pattern"))
}

/// Whether `child` is what `parent` holds in `field`.
fn field_is(parent: &Node<'_>, field: &str, child: &Node<'_>) -> bool {
    parent
        .field_children(field)
        .any(|held| held.node_id() == child.node_id())
}

/// The origin that the statement `binder` gives `name`, when the statement is one plain
/// assignment to the name.
fn assigned<'t>(binder: &Node<'t>, name: &str) -> Option<Origin<'t>> {
    let assignment = binder
        .child(0)
        .filter(|_| binder.kind() == "expression_statement")?;
    let left = assignment
        .field("left")
        .filter(|_| assignment.kind() == "assignment")?;
    (left.kind() == "identifier" && left.text() == name).then(|| Origin {
        annotation: assignment.field("type"),
        binding: Binding::Assigned(assignment.field("right")),
    })
}

/// The origin of `name` as a parameter of `function`. `None` for `*args` and `**kwargs`, and
/// for a name the function takes from the code around it.
fn parameter<'t>(function: &Node<'t>, name: &str) -> Option<Origin<'t>> {
    let mut position = Some(0);
    for declared in function.field("parameters")?.children() {
        let (identifier, annotation) = match &*declared.kind() {
            "identifier" => (Some(declared.clone()), None),
            "default_parameter" | "typed_default_parameter" => {
                (declared.field("name"), declared.field("type"))
            }
            "typed_parameter" => (declared.child(0), declared.field("type")),
            "list_splat_pattern" | "keyword_separator" => (None, None),
            _ => continue,
        };
        match identifier.filter(|identifier| identifier.kind() == "identifier") {
            Some(identifier) if identifier.text() == name => {
                return Some(Origin {
                    annotation,
                    binding: Binding::Parameter(Parameter {
                        function: function.clone(),
                        name: name.to_owned(),
                        position,
                    }),
                });
            }
            Some(_) => position = position.map(|position| position + 1),
            None => position = None,
        }
    }
    None
}

/// The argument that each call of the parameter's function passes for it.
///
/// `None` when the file does not show every call: the function is a method or has a decorator,
/// its name is used for something other than a call, or a call fills the parameter in a way
/// that cannot be read, such as `**options`. A function that is never called gives no arguments.
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
fn passed<'t>(parameter: &Parameter<'t>) -> Option<Vec<Node<'t>>> {
    let function = &parameter.function;
    let around = function.parent()?;
    let is_method = around.kind() == "block"
        && around
            .parent()
            .is_some_and(|owner| owner.kind() == "class_definition");
    if is_method || around.kind() == "decorated_definition" {
        return None;
    }
    let defined = function.field("name")?;
    let name = defined.text();
    let mut arguments = Vec::new();
    for node in function.root().root().dfs() {
        if node.kind() != "identifier" || node.text() != name || node.node_id() == defined.node_id()
        {
            continue;
        }
        let parent = node.parent()?;
        match &*parent.kind() {
            "call" if field_is(&parent, "function", &node) => {
                arguments.push(argument(&parent, parameter)?);
            }
            "attribute" if field_is(&parent, "attribute", &node) => {}
            "keyword_argument" if field_is(&parent, "name", &node) => {}
            _ => return None,
        }
    }
    Some(arguments)
}

/// What `call` passes for `parameter`. `None` when the call leaves it to the default, or holds
/// `*args` or `**kwargs`, which can fill any parameter.
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
fn argument<'t>(call: &Node<'t>, parameter: &Parameter<'t>) -> Option<Node<'t>> {
    let arguments = call
        .field("arguments")
        .filter(|list| list.kind() == "argument_list")?;
    let mut by_position = Vec::new();
    let mut by_keyword = None;
    for argument in arguments.named_children() {
        match &*argument.kind() {
            "comment" => {}
            "list_splat" | "dictionary_splat" => return None,
            "keyword_argument" => {
                if argument.field("name")?.text() == parameter.name {
                    by_keyword = argument.field("value");
                }
            }
            _ => by_position.push(argument),
        }
    }
    by_keyword.or_else(|| by_position.into_iter().nth(parameter.position?))
}
