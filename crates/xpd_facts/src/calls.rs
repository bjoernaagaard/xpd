//! What a Python call does besides return its value, read from the syntax of one file.
//!
//! The `optimize` finder and its native fixer both ask this module, so a call that xpd reports as safe to compute once is judged by the same rules as the call
//! that it rewrites. A call is [`CallEffect::Pure`] only when every part of it is known to have no
//! effect, [`CallEffect::Effectful`] when some part of it is known to change state, and
//! [`CallEffect::Unknown`] in between. A function of the same file is summarized from its body,
//! including the names that it reads from the scope around it, so a closure over a loop
//! variable is not taken for a loop-invariant call.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use xpd_models::sets;
use xpd_python::query::{called_method_name, imports_of, is_label, own_nodes, root_name};
use xpd_python::{PyNode, SynField, SynKind};

/// Calls whose result differs from one call to the next, or that are made for their effect.
const IMPURE: &[&str] = sets::builtins::IMPURE;

/// Words that, in the written callee, say that the call talks to state outside the program or
/// draws from a random stream.
const IMPURE_WORDS: &[&str] = sets::builtins::IMPURE_WORDS;

/// Constructors or factories whose return value is a stateful random generator.
const RNG_FACTORIES: &[&str] = sets::builtins::RNG_FACTORIES;

/// Built-in functions that read their arguments and return a value no caller can change.
const PURE_BUILTINS: &[&str] = sets::builtins::PURE_BUILTINS;

/// Methods that read their receiver and return a new value, as `NumPy` arrays, strings and regex
/// matches define them.
const PURE_METHODS: &[&str] = sets::builtins::PURE_METHODS;

/// `NumPy` functions with no effect that return a value computed only from their arguments.
const PURE_NUMPY_FUNCS: &[&str] = sets::numpy::PURE_FUNCTIONS;

/// `SciPy` special functions and normal-distribution methods with no effect.
const PURE_SCIPY: &[&str] = sets::scipy::PURE_FUNCTIONS;

/// How much a call does besides return its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CallEffect {
    /// Nothing: computing it once and reusing the value gives the same program.
    Pure,
    /// The file does not say.
    Unknown,
    /// It changes state, draws from a random stream, or is entered for its effect.
    Effectful,
}

impl CallEffect {
    fn and(self, other: Self) -> Self {
        self.max(other)
    }
}

/// Constructors and factories that allocate a fresh mutable object per call.
const FRESH_ALLOCATORS: &[&str] = sets::builtins::FRESH_ALLOCATORS;

/// What one function of the file does when it is called.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Summary<'t> {
    effect: CallEffect,
    /// The names that its body reads from the scopes around it.
    free_reads: HashSet<&'t str>,
    /// Positional indices of parameters whose referent the body mutates in place.
    mutated_params: HashSet<usize>,
    /// Names of parameters whose referent the body mutates in place.
    mutated_param_names: HashSet<&'t str>,
    /// Whether every return statement yields a newly allocated object (class instance, fresh
    /// container/array, or local factory call) that callers must not alias across calls.
    returns_fresh: bool,
}

/// The names that one scope binds, which decide what a called name in it stands for.
#[derive(Debug, Default)]
struct ScopeNames<'t> {
    defs: HashMap<&'t str, Vec<usize>>,
    other: HashSet<&'t str>,
}

/// The effects of the calls of one Python file. Scopes, random-generator names and function
/// summaries are read when a call first needs them and kept, so a function that nothing in the
/// file calls, such as a test, is never summarized.
pub struct CallEffects<'t> {
    root: PyNode<'t>,
    imports: HashMap<&'t str, String>,
    defs: HashMap<usize, PyNode<'t>>,
    scopes: RefCell<HashMap<u32, Rc<ScopeNames<'t>>>>,
    rng_names: RefCell<HashMap<usize, Rc<HashSet<&'t str>>>>,
    summaries: RefCell<HashMap<usize, Rc<Summary<'t>>>>,
    visiting: RefCell<HashSet<usize>>,
}

impl<'t> CallEffects<'t> {
    /// Reads the imports and the function definitions of the file whose syntax is `root`.
    pub fn of(root: PyNode<'t>) -> Self {
        let mut effects = Self {
            root,
            imports: HashMap::new(),
            defs: HashMap::new(),
            scopes: RefCell::default(),
            rng_names: RefCell::default(),
            summaries: RefCell::default(),
            visiting: RefCell::default(),
        };
        for node in root.dfs() {
            match node.kind() {
                SynKind::ImportStatement | SynKind::ImportFromStatement => {
                    for (bound, target) in imports_of(node) {
                        effects.imports.insert(bound, target);
                    }
                }
                SynKind::FunctionDefinition => {
                    effects.defs.insert(node.range().start, node);
                }
                _ => {}
            }
        }
        effects
    }

    /// The top node of the file.
    pub fn root(&self) -> PyNode<'t> {
        self.root
    }

    /// The effect of evaluating `call`, its callee, its receiver and its arguments together.
    pub fn call(&self, call: PyNode<'t>) -> CallEffect {
        if entered_for_effect(call) {
            return CallEffect::Effectful;
        }
        self.call_alone(call).and(self.parts(call))
    }

    /// The names that evaluating `call` reads, with those that a function of this file that it
    /// calls reads from the scope around it.
    pub fn reads(&self, call: PyNode<'t>) -> HashSet<&'t str> {
        let mut names = HashSet::new();
        for inner in call.dfs() {
            match inner.kind() {
                SynKind::Identifier if !is_label(inner) => {
                    names.insert(inner.text());
                }
                SynKind::Call => {
                    if let Some(summary) = self.local_summary(inner) {
                        names.extend(summary.free_reads.iter().copied());
                    }
                }
                _ => {}
            }
        }
        names
    }

    /// The byte range of the definition of the function of this file that `call` calls.
    pub fn local_definition(&self, call: PyNode<'t>) -> Option<Range<usize>> {
        let start = self.local_def(call)?;
        self.defs.get(&start).map(|def| def.range())
    }

    /// Whether `call` invokes a same-file factory whose return value is a freshly allocated object
    /// that must not be shared across calls or loop iterations.
    pub fn returns_fresh(&self, call: PyNode<'t>) -> bool {
        self.local_summary(call)
            .is_some_and(|summary| summary.returns_fresh)
    }

    /// Root names of arguments that `call` may mutate in place: either parameters that a
    /// same-file callee mutates, or arguments of a bare statement call that is not known pure.
    pub fn mutated_arg_names(&self, call: PyNode<'t>) -> Vec<&'t str> {
        let Some(arguments) = call.field(SynField::Arguments) else {
            return Vec::new();
        };
        if let Some(summary) = self.local_summary(call) {
            if summary.mutated_params.is_empty() && summary.mutated_param_names.is_empty() {
                return Vec::new();
            }
            let mut out = Vec::new();
            let mut pos = 0usize;
            for arg in arguments.named_children() {
                if arg.kind() == SynKind::KeywordArgument {
                    if arg
                        .field(SynField::Name)
                        .is_some_and(|n| summary.mutated_param_names.contains(n.text()))
                        && let Some(val) = arg.field(SynField::Value)
                    {
                        out.extend(root_name(val));
                    }
                } else {
                    if summary.mutated_params.contains(&pos) {
                        out.extend(root_name(arg));
                    }
                    pos += 1;
                }
            }
            return out;
        }
        let is_statement = call
            .parent()
            .is_some_and(|parent| parent.kind() == SynKind::ExpressionStatement);
        if !is_statement || self.call(call) == CallEffect::Pure {
            return Vec::new();
        }
        let mut out = Vec::new();
        for arg in arguments.named_children() {
            let value = if arg.kind() == SynKind::KeywordArgument {
                arg.field(SynField::Value)
            } else {
                Some(arg)
            };
            if let Some(val) = value
                && matches!(
                    val.kind(),
                    SynKind::Identifier | SynKind::Attribute | SynKind::Subscript
                )
            {
                out.extend(root_name(val));
            }
        }
        out
    }

    fn identifier_effect(&self, call: PyNode<'t>, name: &str) -> CallEffect {
        if self.local_def(call).is_some() {
            return self
                .local_summary(call)
                .map_or(CallEffect::Unknown, |summary| summary.effect);
        }
        if self.shadowed(call, name) {
            return CallEffect::Unknown;
        }
        if let Some(target) = self.imports.get(name) {
            return pure_symbol(target);
        }
        if PURE_BUILTINS.contains(&name) {
            CallEffect::Pure
        } else {
            CallEffect::Unknown
        }
    }

    fn attribute_effect(&self, function: PyNode<'t>, name: &str) -> CallEffect {
        let text = function.text();
        let dotted = text
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || c == '_'));
        if dotted
            && let Some(root) = root_name(function)
            && let Some(module) = self.imports.get(&root)
        {
            let rest = text.strip_prefix(root).unwrap_or("");
            return pure_symbol(&format!("{module}{rest}"));
        }
        if PURE_METHODS.contains(&name) {
            CallEffect::Pure
        } else {
            CallEffect::Unknown
        }
    }

    /// The combined effect of the calls nested in `call`'s receiver and arguments.
    pub fn parts(&self, call: PyNode<'t>) -> CallEffect {
        let mut effect = CallEffect::Pure;
        let mut parts = Vec::new();
        if let Some(function) = call.field(SynField::Function)
            && function.kind() == SynKind::Attribute
            && let Some(object) = function.field(SynField::Object)
        {
            parts.push(object);
        }
        if let Some(arguments) = call.field(SynField::Arguments) {
            parts.push(arguments);
        }
        for part in parts {
            for inner in part.dfs() {
                match inner.kind() {
                    SynKind::Call => effect = effect.and(self.call_alone(inner)),
                    SynKind::Await | SynKind::Yield | SynKind::NamedExpression => {
                        effect = CallEffect::Effectful;
                    }
                    SynKind::Lambda => effect = effect.and(CallEffect::Unknown),
                    _ => {}
                }
            }
        }
        effect
    }

    /// The effect of `call` without the calls nested in it, which [`Self::parts`] walks.
    fn call_alone(&self, call: PyNode<'t>) -> CallEffect {
        let Some(function) = call.field(SynField::Function) else {
            return CallEffect::Unknown;
        };
        let Some(name) = called_method_name(call) else {
            return CallEffect::Unknown;
        };
        if self.flagged(call, function, name) {
            return CallEffect::Effectful;
        }
        match function.kind() {
            SynKind::Identifier => self.identifier_effect(call, name),
            SynKind::Attribute => self.attribute_effect(function, name),
            _ => CallEffect::Unknown,
        }
    }

    /// Whether the name or the arguments of `call` alone say that it changes state or draws
    /// from a random stream.
    fn flagged(&self, call: PyNode<'t>, function: PyNode<'t>, name: &str) -> bool {
        let written = function.text();
        IMPURE.contains(&name)
            || RNG_FACTORIES.contains(&name)
            || IMPURE_WORDS
                .iter()
                .any(|word| contains_ignoring_case(written, word))
            || self.draws_from_rng(call)
    }

    /// Whether `call` passes a random generator, or calls a method of one, so that each call
    /// advances its stream.
    fn draws_from_rng(&self, call: PyNode<'t>) -> bool {
        let local = enclosing_function(call).map(|def| self.rng_names_of(def));
        let is_rng =
            |name: &str| local.as_ref().is_some_and(|names| names.contains(name)) || rng_word(name);
        if let Some(function) = call.field(SynField::Function)
            && function.kind() == SynKind::Attribute
            && root_name(function).is_some_and(&is_rng)
        {
            return true;
        }
        call.field(SynField::Arguments).is_some_and(|arguments| {
            arguments
                .dfs()
                .filter(|inner| inner.kind() == SynKind::Identifier && !is_label(*inner))
                .any(|inner| is_rng(inner.text()))
        })
    }

    fn rng_names_of(&self, def: PyNode<'t>) -> Rc<HashSet<&'t str>> {
        let start = def.range().start;
        if let Some(names) = self.rng_names.borrow().get(&start) {
            return Rc::clone(names);
        }
        let names = Rc::new(rng_names(def));
        self.rng_names.borrow_mut().insert(start, Rc::clone(&names));
        names
    }

    fn scope(&self, node: PyNode<'t>) -> Rc<ScopeNames<'t>> {
        let key = node.index();
        if let Some(names) = self.scopes.borrow().get(&key) {
            return Rc::clone(names);
        }
        let names = Rc::new(scope_names(node));
        self.scopes.borrow_mut().insert(key, Rc::clone(&names));
        names
    }

    /// The summary of the function of this file that the plain name `call` calls stands for.
    fn local_summary(&self, call: PyNode<'t>) -> Option<Rc<Summary<'t>>> {
        self.summary(self.local_def(call)?)
    }

    /// The start of the definition of the function of this file that the plain name `call`
    /// calls stands for, found scope by scope from the inside out.
    fn local_def(&self, call: PyNode<'t>) -> Option<usize> {
        let function = call
            .field(SynField::Function)
            .filter(|f| f.kind() == SynKind::Identifier)?;
        let name = function.text();
        for scope in call
            .ancestors()
            .filter(|above| matches!(above.kind(), SynKind::FunctionDefinition | SynKind::Module))
        {
            let names = self.scope(scope);
            match names.defs.get(name) {
                Some(starts) if starts.len() == 1 && !names.other.contains(name) => {
                    return Some(starts[0]);
                }
                Some(_) => return None,
                None if names.other.contains(name) => return None,
                None => {}
            }
        }
        None
    }

    /// Whether a scope around `call` binds `name` to something other than an import.
    fn shadowed(&self, call: PyNode<'t>, name: &str) -> bool {
        call.ancestors()
            .filter(|above| above.kind() == SynKind::FunctionDefinition)
            .any(|scope| {
                let names = self.scope(scope);
                names.other.contains(name) || names.defs.contains_key(name)
            })
    }

    /// The summary of the function defined at byte `start`, read on first use. A function that
    /// reaches itself through its calls is [`CallEffect::Unknown`].
    fn summary(&self, start: usize) -> Option<Rc<Summary<'t>>> {
        if let Some(summary) = self.summaries.borrow().get(&start) {
            return Some(Rc::clone(summary));
        }
        let def = self.defs.get(&start)?;
        if !self.visiting.borrow_mut().insert(start) {
            return None;
        }
        let own = self.def_facts(*def);
        let mut effect = own.effect;
        let mut free_reads = own.free_reads;
        let mut complete = true;
        for callee in own.callees {
            if let Some(summary) = self.summary(callee) {
                effect = effect.and(summary.effect);
                free_reads.extend(
                    (summary.free_reads.iter())
                        .filter(|name| !own.bound.contains(*name))
                        .copied(),
                );
            } else {
                effect = effect.and(CallEffect::Unknown);
                complete = false;
            }
        }
        let mut returns_fresh = own.returns_fresh;
        if returns_fresh && !own.return_callees.is_empty() {
            returns_fresh = own.return_callees.iter().all(|&callee| {
                self.summary(callee)
                    .is_some_and(|summary| summary.returns_fresh)
            });
        }
        self.visiting.borrow_mut().remove(&start);
        let summary = Rc::new(Summary {
            effect,
            free_reads,
            mutated_params: own.mutated_params,
            mutated_param_names: own.mutated_param_names,
            returns_fresh,
        });
        if complete {
            self.summaries
                .borrow_mut()
                .insert(start, Rc::clone(&summary));
        }
        Some(summary)
    }

    /// Records `target`'s root parameter in `facts` when `target` mutates a parameter by index.
    fn record_mutated_param(
        target: PyNode<'t>,
        param_index: &HashMap<&str, usize>,
        facts: &mut DefFacts<'t>,
    ) {
        if let Some(root) = root_name(target)
            && let Some(&idx) = param_index.get(root)
        {
            facts.mutated_params.insert(idx);
            facts.mutated_param_names.insert(root);
        }
    }

    /// What the body of `def` does on its own, and the functions of this file that it calls.
    fn def_facts(&self, def: PyNode<'t>) -> DefFacts<'t> {
        let mut facts = DefFacts {
            effect: CallEffect::Pure,
            free_reads: HashSet::new(),
            callees: Vec::new(),
            bound: HashSet::new(),
            mutated_params: HashSet::new(),
            mutated_param_names: HashSet::new(),
            returns_fresh: false,
            return_callees: Vec::new(),
        };
        let Some(body) = def.field(SynField::Body) else {
            facts.effect = CallEffect::Unknown;
            return facts;
        };
        (facts.returns_fresh, facts.return_callees) = self.body_returns_fresh(body);
        let ordered_params = def
            .field(SynField::Parameters)
            .map_or_default(|params| ordered_parameter_names(params));
        let param_index: HashMap<_, _> = (ordered_params.iter().enumerate())
            .map(|(idx, name)| (*name, idx))
            .collect();
        if let Some(params) = def.field(SynField::Parameters) {
            facts.bound.extend(parameter_names(params));
        }
        let names = self.scope(def);
        facts
            .bound
            .extend(names.other.iter().chain(names.defs.keys()).copied());
        let owned = owned_locals(body);
        for node in own_nodes(body) {
            match node.kind() {
                SynKind::GlobalStatement
                | SynKind::NonlocalStatement
                | SynKind::Yield
                | SynKind::Await => {
                    facts.effect = CallEffect::Effectful;
                }
                SynKind::Assignment | SynKind::AugmentedAssignment => {
                    if let Some(left) = node.field(SynField::Left) {
                        if mutates_shared(left, &owned) {
                            facts.effect = CallEffect::Effectful;
                        }
                        if node.kind() == SynKind::AugmentedAssignment
                            || matches!(left.kind(), SynKind::Attribute | SynKind::Subscript)
                        {
                            Self::record_mutated_param(left, &param_index, &mut facts);
                        }
                    }
                }
                SynKind::DeleteStatement => {
                    for target in node.named_children() {
                        if mutates_shared(target, &owned) {
                            facts.effect = CallEffect::Effectful;
                        }
                        if matches!(target.kind(), SynKind::Attribute | SynKind::Subscript) {
                            Self::record_mutated_param(target, &param_index, &mut facts);
                        }
                    }
                }
                SynKind::Call => {
                    if let Some(function) = node
                        .field(SynField::Function)
                        .filter(|f| f.kind() == SynKind::Attribute)
                        && !called_method_name(node)
                            .is_some_and(|name| PURE_METHODS.contains(&name))
                    {
                        Self::record_mutated_param(function, &param_index, &mut facts);
                    }
                    match self.local_def(node) {
                        Some(callee) => {
                            facts.callees.push(callee);
                            if node.field(SynField::Function).is_some_and(|function| {
                                self.flagged(node, function, function.text())
                            }) {
                                facts.effect = CallEffect::Effectful;
                            }
                        }
                        None => facts.effect = facts.effect.and(self.call_alone(node)),
                    }
                }
                SynKind::Identifier if !is_label(node) => {
                    let name = node.text();
                    if !facts.bound.contains(name) {
                        facts.free_reads.insert(name);
                    }
                }
                _ => {}
            }
        }
        facts
    }

    /// Whether every `return` statement in `body` yields a freshly allocated object (or a local
    /// callee whose summary must also be fresh, returned in the second tuple element).
    fn body_returns_fresh(&self, body: PyNode<'t>) -> (bool, Vec<usize>) {
        let nodes = own_nodes(body);
        let mut fresh_locals = HashSet::new();
        let mut fresh_local_callees: HashMap<&'t str, usize> = HashMap::new();
        let mut non_fresh_locals = HashSet::new();
        for node in &nodes {
            if node.kind() == SynKind::Assignment
                && let Some(left) = node
                    .field(SynField::Left)
                    .filter(|l| l.kind() == SynKind::Identifier)
                && let Some(right) = node.field(SynField::Right)
            {
                let name = left.text();
                if expr_allocates_fresh(right, &fresh_locals) {
                    fresh_locals.insert(name);
                } else if right.kind() == SynKind::Call
                    && let Some(callee) = self.local_def(right)
                {
                    fresh_local_callees.insert(name, callee);
                } else {
                    non_fresh_locals.insert(name);
                }
            }
        }
        fresh_locals.retain(|name| !non_fresh_locals.contains(name));
        let mut saw_return = false;
        let mut all_fresh = true;
        let mut return_callees = Vec::new();
        for node in &nodes {
            if node.kind() != SynKind::ReturnStatement {
                continue;
            }
            let Some(value) = node.named_children().next() else {
                all_fresh = false;
                continue;
            };
            saw_return = true;
            if expr_allocates_fresh(value, &fresh_locals) {
                continue;
            }
            if value.kind() == SynKind::Call
                && let Some(callee) = self.local_def(value)
            {
                return_callees.push(callee);
                continue;
            }
            if value.kind() == SynKind::Identifier
                && !non_fresh_locals.contains(value.text())
                && let Some(&callee) = fresh_local_callees.get(value.text())
            {
                return_callees.push(callee);
                continue;
            }
            all_fresh = false;
        }
        (saw_return && all_fresh, return_callees)
    }
}

/// Whether `expr` directly constructs a fresh mutable value or references a fresh local binding.
fn expr_allocates_fresh<'t>(expr: PyNode<'t>, fresh_locals: &HashSet<&'t str>) -> bool {
    match expr.kind() {
        SynKind::ParenthesizedExpression => expr
            .named_children()
            .next()
            .is_some_and(|inner| expr_allocates_fresh(inner, fresh_locals)),
        SynKind::List
        | SynKind::Dictionary
        | SynKind::Set
        | SynKind::ListComprehension
        | SynKind::DictionaryComprehension
        | SynKind::SetComprehension => true,
        SynKind::BinaryOperator
            if expr
                .field(SynField::Operator)
                .is_some_and(|op| matches!(op.text(), "*" | "+" | "|")) =>
        {
            expr.named_children()
                .any(|operand| expr_allocates_fresh(operand, fresh_locals))
        }
        SynKind::Tuple | SynKind::ConditionalExpression => expr
            .named_children()
            .any(|part| expr_allocates_fresh(part, fresh_locals)),
        SynKind::Identifier => fresh_locals.contains(expr.text()),
        SynKind::Call => called_method_name(expr).is_some_and(|name| {
            name.starts_with(char::is_uppercase) || FRESH_ALLOCATORS.contains(&name)
        }),
        _ => false,
    }
}

/// What one function body does on its own, before the functions it calls are known.
struct DefFacts<'t> {
    effect: CallEffect,
    free_reads: HashSet<&'t str>,
    /// The starts of the definitions of the functions of this file that it calls.
    callees: Vec<usize>,
    /// Its parameters and the names it binds, which a callee's free read does not escape.
    bound: HashSet<&'t str>,
    /// Positional indices of parameters mutated by this body.
    mutated_params: HashSet<usize>,
    /// Names of parameters mutated by this body.
    mutated_param_names: HashSet<&'t str>,
    /// Whether every direct return allocates a fresh value (subject to `return_callees`).
    returns_fresh: bool,
    /// Local callees directly returned that must also return fresh values.
    return_callees: Vec<usize>,
}

/// Whether `call` is the context manager of a `with` statement, which runs for its effect on
/// entry and exit each time.
fn entered_for_effect(call: PyNode<'_>) -> bool {
    call.ancestors()
        .take_while(|above| !matches!(above.kind(), SynKind::Block | SynKind::Call))
        .any(|above| matches!(above.kind(), SynKind::WithItem | SynKind::WithClause))
}

fn pure_symbol(symbol: &str) -> CallEffect {
    let pure = symbol == "re.compile"
        || symbol.starts_with("math.")
        || symbol.starts_with("cmath.")
        || symbol
            .strip_prefix("numpy.")
            .is_some_and(|rest| PURE_NUMPY_FUNCS.contains(&rest))
        || symbol
            .strip_prefix("scipy.")
            .is_some_and(|rest| PURE_SCIPY.contains(&rest));
    if pure {
        CallEffect::Pure
    } else {
        CallEffect::Unknown
    }
}

/// Whether a name, by its words, holds a random generator.
fn rng_word(name: &str) -> bool {
    contains_ignoring_case(name, "rng")
        || name.eq_ignore_ascii_case("random_state")
        || name.eq_ignore_ascii_case("generator")
}

/// Whether `text` contains the lowercase ASCII `word`, in any letter case.
fn contains_ignoring_case(text: &str, word: &str) -> bool {
    text.as_bytes()
        .windows(word.len())
        .any(|window| window.eq_ignore_ascii_case(word.as_bytes()))
}

/// Local names of `def` that are bound to a random generator or to a name holding one.
fn rng_names(def: PyNode<'_>) -> HashSet<&str> {
    let mut names = HashSet::new();
    let Some(body) = def.field(SynField::Body) else {
        return names;
    };
    for node in own_nodes(body) {
        if node.kind() == SynKind::Assignment
            && let Some(left) = node
                .field(SynField::Left)
                .filter(|l| l.kind() == SynKind::Identifier)
            && let Some(right) = node.field(SynField::Right)
            && right.dfs().any(|inner| match inner.kind() {
                SynKind::Call => {
                    called_method_name(inner).is_some_and(|name| RNG_FACTORIES.contains(&name))
                }
                SynKind::Identifier => names.contains(inner.text()) || rng_word(inner.text()),
                _ => false,
            })
        {
            names.insert(left.text());
        }
    }
    names
}

fn enclosing_function(node: PyNode<'_>) -> Option<PyNode<'_>> {
    node.ancestors()
        .find(|above| above.kind() == SynKind::FunctionDefinition)
}

/// The names that the scope of `node`, a module or a function, binds: its functions apart from
/// every other binding.
fn scope_names(node: PyNode<'_>) -> ScopeNames<'_> {
    let mut names = ScopeNames::default();
    let start = if node.kind() == SynKind::Module {
        Some(node)
    } else {
        node.field(SynField::Body)
    };
    if node.kind() == SynKind::FunctionDefinition
        && let Some(params) = node.field(SynField::Parameters)
    {
        names.other.extend(parameter_names(params));
    }
    let Some(start) = start else {
        return names;
    };
    let mut stack = vec![start];
    while let Some(current) = stack.pop() {
        for child in current.children() {
            match child.kind() {
                SynKind::FunctionDefinition => {
                    if let Some(name) = child.field(SynField::Name) {
                        names
                            .defs
                            .entry(name.text())
                            .or_default()
                            .push(child.range().start);
                    }
                }
                SynKind::ClassDefinition => {
                    if let Some(name) = child.field(SynField::Name) {
                        names.other.insert(name.text());
                    }
                }
                SynKind::Lambda => {}
                SynKind::DecoratedDefinition => {
                    if let Some(definition) = child.field(SynField::Definition)
                        && let Some(name) = definition.field(SynField::Name)
                    {
                        names.other.insert(name.text());
                    }
                }
                kind => {
                    match kind {
                        SynKind::Assignment
                        | SynKind::AugmentedAssignment
                        | SynKind::ForStatement
                        | SynKind::ForInClause => {
                            if let Some(left) = child.field(SynField::Left) {
                                bound_targets(left, &mut names.other);
                            }
                        }
                        SynKind::NamedExpression => {
                            if let Some(name) = child.field(SynField::Name) {
                                names.other.insert(name.text());
                            }
                        }
                        SynKind::AsPattern => {
                            if let Some(alias) = child.field(SynField::Alias) {
                                bound_targets(alias, &mut names.other);
                            }
                        }
                        SynKind::GlobalStatement | SynKind::NonlocalStatement => {
                            for target in child.named_children() {
                                names.other.insert(target.text());
                            }
                        }
                        SynKind::ImportStatement | SynKind::ImportFromStatement
                            if node.kind() != SynKind::Module =>
                        {
                            for (bound, _) in imports_of(child) {
                                names.other.insert(bound);
                            }
                        }
                        _ => {}
                    }
                    stack.push(child);
                }
            }
        }
    }
    names
}

fn bound_targets<'t>(target: PyNode<'t>, names: &mut HashSet<&'t str>) {
    match target.kind() {
        SynKind::Identifier => {
            names.insert(target.text());
        }
        SynKind::Attribute | SynKind::Subscript => {}
        _ => {
            for child in target.named_children() {
                bound_targets(child, names);
            }
        }
    }
}

/// Positional parameter names of a `parameters` node in declaration order.
fn ordered_parameter_names(params: PyNode<'_>) -> Vec<&str> {
    let mut names = Vec::new();
    for child in params.children() {
        match child.kind() {
            SynKind::Identifier => names.push(child.text()),
            SynKind::DefaultParameter | SynKind::TypedDefaultParameter => {
                if let Some(name) = child.field(SynField::Name) {
                    names.push(name.text());
                }
            }
            SynKind::TypedParameter => {
                if let Some(ident) = child.children().find(|n| n.kind() == SynKind::Identifier) {
                    names.push(ident.text());
                }
            }
            _ => {}
        }
    }
    names
}

/// The parameter names of a `parameters` node.
fn parameter_names(params: PyNode<'_>) -> HashSet<&str> {
    let mut names = HashSet::new();
    for child in params.children() {
        match child.kind() {
            SynKind::Identifier => {
                names.insert(child.text());
            }
            SynKind::DefaultParameter | SynKind::TypedDefaultParameter => {
                if let Some(name) = child.field(SynField::Name) {
                    names.insert(name.text());
                }
            }
            SynKind::TypedParameter
            | SynKind::ListSplatPattern
            | SynKind::DictionarySplatPattern => {
                if let Some(ident) = child.children().find(|n| n.kind() == SynKind::Identifier) {
                    names.insert(ident.text());
                }
            }
            _ => {}
        }
    }
    names
}

/// Local names of `body` bound only to values built in it, which no caller can see: a call
/// result, a literal, a comprehension or an arithmetic expression.
fn owned_locals(body: PyNode<'_>) -> HashSet<&str> {
    let mut owned = HashSet::new();
    let mut aliased = HashSet::new();
    for node in own_nodes(body) {
        if node.kind() == SynKind::Assignment
            && let Some(left) = node
                .field(SynField::Left)
                .filter(|l| l.kind() == SynKind::Identifier)
        {
            let built = node.field(SynField::Right).is_some_and(|right| {
                matches!(
                    right.kind(),
                    SynKind::Call
                        | SynKind::List
                        | SynKind::Dictionary
                        | SynKind::Set
                        | SynKind::Tuple
                        | SynKind::ListComprehension
                        | SynKind::DictionaryComprehension
                        | SynKind::SetComprehension
                        | SynKind::BinaryOperator
                        | SynKind::UnaryOperator
                        | SynKind::Integer
                        | SynKind::Float
                        | SynKind::String
                        | SynKind::True
                        | SynKind::False
                        | SynKind::NoneLiteral
                )
            });
            let name = left.text();
            if built {
                owned.insert(name);
            } else {
                aliased.insert(name);
            }
        }
    }
    owned.retain(|name| !aliased.contains(name));
    owned
}

/// Whether assigning to or deleting `target` changes an object that the caller can see.
fn mutates_shared<'t>(target: PyNode<'t>, owned: &HashSet<&'t str>) -> bool {
    match target.kind() {
        SynKind::Attribute | SynKind::Subscript => {
            root_name(target).is_none_or(|root| !owned.contains(root))
        }
        SynKind::Identifier => false,
        _ => target
            .named_children()
            .any(|child| mutates_shared(child, owned)),
    }
}

#[cfg(test)]
mod tests {
    use xpd_python::SyntaxView;

    use super::*;

    /// Asks `question` about the last call of `source` that is written `call`.
    fn ask<T>(
        source: &str,
        call: &str,
        question: impl for<'t> FnOnce(&CallEffects<'t>, PyNode<'t>) -> T,
    ) -> T {
        let view = SyntaxView::parse(source);
        let effects = CallEffects::of(view.root(source));
        let start = source.rfind(call).expect("the source holds the call");
        let node = effects
            .root()
            .find(SynKind::Call, &(start..start + call.len()))
            .expect("the text is a call");
        question(&effects, node)
    }

    fn effect(source: &str, call: &str) -> CallEffect {
        ask(source, call, |effects, call| effects.call(call))
    }

    fn sorted(names: impl IntoIterator<Item = impl ToString>) -> Vec<String> {
        let mut names: Vec<_> = (names.into_iter()).map(|name| name.to_string()).collect();
        names.sort();
        names
    }

    #[test]
    fn a_call_is_as_pure_as_its_least_pure_part() {
        for (source, call, expected) in [
            (
                "import numpy as np\nnp.exp(x)\n",
                "np.exp(x)",
                CallEffect::Pure,
            ),
            (
                "import math\nmath.sqrt(x)\n",
                "math.sqrt(x)",
                CallEffect::Pure,
            ),
            ("sum(x)\n", "sum(x)", CallEffect::Pure),
            ("load(x)\n", "load(x)", CallEffect::Unknown),
            ("sum(load(x))\n", "sum(load(x))", CallEffect::Unknown),
            ("sum(y := x)\n", "sum(y := x)", CallEffect::Effectful),
            ("sum(rng)\n", "sum(rng)", CallEffect::Effectful),
            ("with sum(x): ...\n", "sum(x)", CallEffect::Effectful),
            ("def f(sum):\n    sum(x)\n", "sum(x)", CallEffect::Unknown),
        ] {
            assert_eq!(effect(source, call), expected, "{source}");
        }
    }

    #[test]
    fn a_function_of_the_file_does_what_its_body_does() {
        for (body, expected) in [
            ("return x + 1", CallEffect::Pure),
            ("y = [x]\n    y[0] = 1\n    return y", CallEffect::Pure),
            ("x[0] = 1", CallEffect::Effectful),
            ("global z\n    z = x", CallEffect::Effectful),
            ("return load(x)", CallEffect::Unknown),
            ("return f(x)", CallEffect::Unknown),
        ] {
            let source = format!("def f(x):\n    {body}\n\n\nf(a)\n");
            assert_eq!(effect(&source, "f(a)"), expected, "{source}");
        }
    }

    #[test]
    fn a_call_reads_what_the_function_takes_from_around_it() {
        let source =
            "def g():\n    return z\n\n\ndef f(x):\n    return x + y + g()\n\n\nf(a.b, c=d)\n";
        ask(source, "f(a.b, c=d)", |effects, call| {
            assert_eq!(sorted(effects.reads(call)), ["a", "d", "f", "g", "y", "z"]);
            let definition = effects.local_definition(call).unwrap();
            assert!(source[definition].starts_with("def f"));
        });
    }

    #[test]
    fn a_call_changes_the_arguments_that_the_body_changes() {
        for (source, changed) in [
            (
                "def f(x, y):\n    x[0] = 1\n    return y\n\n\nf(a, y=b)\n",
                vec!["a"],
            ),
            ("def f(x, y):\n    y.append(1)\n\n\nf(a, y=b)\n", vec!["b"]),
            ("def f(x, y):\n    return x\n\n\nf(a, y=b)\n", vec![]),
            ("f(a, y=b)\n", vec!["a", "b"]),
            ("c = f(a, y=b)\n", vec![]),
        ] {
            let found = ask(source, "f(a, y=b)", |effects, call| {
                sorted(effects.mutated_arg_names(call))
            });
            assert_eq!(found, changed, "{source}");
        }
    }

    #[test]
    fn a_factory_gives_each_caller_its_own_object() {
        for (body, fresh) in [
            ("return []", true),
            ("y = {}\n    return y", true),
            ("return Model(x)", true),
            ("return g()", true),
            ("return x", false),
            ("if x:\n        return []\n    return x", false),
        ] {
            let source = format!("def g():\n    return []\n\n\ndef f(x):\n    {body}\n\n\nf(a)\n");
            let found = ask(&source, "f(a)", |effects, call| effects.returns_fresh(call));
            assert_eq!(found, fresh, "{source}");
        }
    }
}
