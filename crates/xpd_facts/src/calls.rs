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
use xpd_python::query::{
    called_method_name, code_children, imports_of, is_bound, is_label, is_parameter_name,
    own_nodes, root_name,
};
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

/// Pure calls whose result may be, or may share memory with, an object that they were given.
const MAY_ALIAS: &[&str] = &["max", "min", "ravel", "reshape", "squeeze", "transpose"];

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
    /// The imported names, each with what it stands for.
    imports: HashMap<&'t str, String>,
    other: HashSet<&'t str>,
}

/// What a name stands for where it is read.
enum Binding {
    Import(String),
    Other,
    /// Nothing in the file binds it, or only the module does.
    Unbound,
}

/// The effects of the calls of one Python file. Scopes, random-generator names and function
/// summaries are read when a call first needs them and kept, so a function that nothing in the
/// file calls, such as a test, is never summarized.
pub struct CallEffects<'t> {
    root: PyNode<'t>,
    defs: HashMap<usize, PyNode<'t>>,
    scopes: RefCell<HashMap<u32, Rc<ScopeNames<'t>>>>,
    rng_names: RefCell<HashMap<usize, Rc<HashSet<&'t str>>>>,
    summaries: RefCell<HashMap<usize, Rc<Summary<'t>>>>,
    visiting: RefCell<HashSet<usize>>,
}

impl<'t> CallEffects<'t> {
    /// Reads the function definitions of the file whose syntax is `root`.
    pub fn of(root: PyNode<'t>) -> Self {
        let mut effects = Self {
            root,
            defs: HashMap::new(),
            scopes: RefCell::default(),
            rng_names: RefCell::default(),
            summaries: RefCell::default(),
            visiting: RefCell::default(),
        };
        for node in root.dfs() {
            if node.kind() == SynKind::FunctionDefinition {
                effects.defs.insert(node.range().start, node);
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
            let mut after_splat = false;
            for arg in code_children(arguments) {
                match arg.kind() {
                    SynKind::KeywordArgument => {
                        if arg
                            .field(SynField::Name)
                            .is_some_and(|n| summary.mutated_param_names.contains(n.text()))
                            && let Some(val) = arg.field(SynField::Value)
                        {
                            out.extend(root_name(val));
                        }
                    }
                    SynKind::DictionarySplat => {
                        if !summary.mutated_param_names.is_empty() {
                            out.extend(code_children(arg).next().and_then(root_name));
                        }
                    }
                    kind => {
                        let splat = kind == SynKind::ListSplat;
                        after_splat |= splat;
                        let changed = if after_splat {
                            summary.mutated_params.iter().any(|param| *param >= pos)
                        } else {
                            summary.mutated_params.contains(&pos)
                        };
                        if changed {
                            let value = if splat {
                                code_children(arg).next()
                            } else {
                                Some(arg)
                            };
                            out.extend(value.and_then(root_name));
                        }
                        pos += usize::from(!after_splat);
                    }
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
        match self.binding(call, name) {
            Binding::Import(target) => pure_symbol(&target),
            Binding::Unbound if PURE_BUILTINS.contains(&name) => CallEffect::Pure,
            Binding::Unbound | Binding::Other => CallEffect::Unknown,
        }
    }

    fn attribute_effect(&self, function: PyNode<'t>, name: &str) -> CallEffect {
        let text = function.text();
        let dotted = text
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || c == '_'));
        if dotted
            && let Some(root) = root_name(function)
            && let Binding::Import(module) = self.binding(function, root)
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
        if comprehension_binds(function) {
            return None;
        }
        for scope in call
            .ancestors()
            .filter(|above| matches!(above.kind(), SynKind::FunctionDefinition | SynKind::Module))
        {
            let names = self.scope(scope);
            let other = names.other.contains(name)
                || (scope.kind() != SynKind::Module && names.imports.contains_key(name));
            match names.defs.get(name) {
                Some(starts) if starts.len() == 1 && !other => return Some(starts[0]),
                Some(_) => return None,
                None if other => return None,
                None => {}
            }
        }
        None
    }

    /// What `name` stands for at `node`, found scope by scope from the inside out. A binding of
    /// the module counts only when it is an import.
    fn binding(&self, node: PyNode<'t>, name: &str) -> Binding {
        if around_comprehensions(node).any(|clause| binds_in_clause(clause, name)) {
            return Binding::Other;
        }
        for scope in node
            .ancestors()
            .filter(|above| above.kind() == SynKind::FunctionDefinition)
        {
            let names = self.scope(scope);
            if names.other.contains(name) || names.defs.contains_key(name) {
                return Binding::Other;
            }
            if let Some(target) = names.imports.get(name) {
                return Binding::Import(target.clone());
            }
        }
        match self.scope(self.root).imports.get(name) {
            Some(target) => Binding::Import(target.clone()),
            None => Binding::Unbound,
        }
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

    /// Records in `facts` that the body mutates `root` when that is a parameter.
    fn record_mutated_param(
        root: Option<&'t str>,
        params: &ParamSlots<'t>,
        facts: &mut DefFacts<'t>,
    ) {
        if let Some(root) = root {
            if let Some(&idx) = params.positional.get(root) {
                facts.mutated_params.insert(idx);
            }
            if params.keyword.contains(root) {
                facts.mutated_param_names.insert(root);
            }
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
        let param_slots = def
            .field(SynField::Parameters)
            .map_or_else(ParamSlots::default, parameter_slots);
        if let Some(params) = def.field(SynField::Parameters) {
            facts.bound.extend(parameter_names(params));
        }
        let names = self.scope(def);
        facts.bound.extend(
            (names.other.iter())
                .chain(names.defs.keys())
                .chain(names.imports.keys())
                .copied(),
        );
        let owned = self.owned_locals(body);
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
                            Self::record_mutated_param(root_name(left), &param_slots, &mut facts);
                        }
                    }
                }
                SynKind::DeleteStatement => {
                    for target in node.named_children() {
                        if mutates_shared(target, &owned) {
                            facts.effect = CallEffect::Effectful;
                        }
                        if matches!(target.kind(), SynKind::Attribute | SynKind::Subscript) {
                            Self::record_mutated_param(root_name(target), &param_slots, &mut facts);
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
                        Self::record_mutated_param(root_name(function), &param_slots, &mut facts);
                    }
                    match self.local_def(node) {
                        Some(callee) => {
                            if !facts.callees.contains(&callee) {
                                facts.callees.push(callee);
                            }
                            for name in self.mutated_arg_names(node) {
                                Self::record_mutated_param(Some(name), &param_slots, &mut facts);
                            }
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
                    if !facts.bound.contains(name) && !comprehension_binds(node) {
                        facts.free_reads.insert(name);
                    }
                }
                _ => {}
            }
        }
        facts
    }

    /// Local names of `body` bound only to values built in it, which no caller can see: a new
    /// call result, a literal, a comprehension or an arithmetic expression.
    fn owned_locals(&self, body: PyNode<'t>) -> HashSet<&'t str> {
        let mut owned = HashSet::new();
        let mut aliased = HashSet::new();
        for node in own_nodes(body) {
            if node.kind() != SynKind::Identifier || !is_bound(node) {
                continue;
            }
            let built = match node.parent().map(|parent| (parent, parent.kind())) {
                Some((assignment, SynKind::Assignment)) => (assignment.field(SynField::Right))
                    .is_some_and(|value| self.builds_own_value(value)),
                Some((
                    _,
                    SynKind::AugmentedAssignment | SynKind::DeleteStatement | SynKind::ForInClause,
                )) => continue,
                _ => false,
            };
            if built {
                owned.insert(node.text());
            } else {
                aliased.insert(node.text());
            }
        }
        owned.retain(|name| !aliased.contains(name));
        owned
    }

    fn builds_own_value(&self, value: PyNode<'t>) -> bool {
        match value.kind() {
            SynKind::Call if self.local_def(value).is_some() => self.returns_fresh(value),
            SynKind::Call => {
                called_method_name(value).is_none_or(|name| !MAY_ALIAS.contains(&name))
            }
            kind => matches!(
                kind,
                SynKind::List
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
            ),
        }
    }

    /// Whether every `return` statement in `body` yields a freshly allocated object (or local
    /// callees whose summaries must all be fresh, returned in the second tuple element).
    fn body_returns_fresh(&self, body: PyNode<'t>) -> (bool, Vec<usize>) {
        let mut env = FreshEnv::new();
        let mut check = ReturnCheck {
            saw_return: false,
            all_fresh: true,
            return_callees: Vec::new(),
        };
        self.walk_fresh_block(body, &mut env, &mut check);
        (check.saw_return && check.all_fresh, check.return_callees)
    }

    fn walk_fresh_block(
        &self,
        block: PyNode<'t>,
        env: &mut FreshEnv<'t>,
        check: &mut ReturnCheck,
    ) -> bool {
        for stmt in block.named_children() {
            if self.walk_fresh_stmt(stmt, env, check) {
                return true;
            }
        }
        false
    }

    fn walk_fresh_stmt(
        &self,
        stmt: PyNode<'t>,
        env: &mut FreshEnv<'t>,
        check: &mut ReturnCheck,
    ) -> bool {
        match stmt.kind() {
            SynKind::Comment | SynKind::LineContinuation => false,
            SynKind::ExpressionStatement => {
                if let Some(assign) = stmt
                    .named_children()
                    .find(|child| !is_trivia(*child))
                    .filter(|child| child.kind() == SynKind::Assignment)
                {
                    self.eval_assignment(assign, env);
                } else {
                    clear_bound_in(stmt, env);
                }
                false
            }
            SynKind::Assignment => {
                self.eval_assignment(stmt, env);
                false
            }
            SynKind::ReturnStatement => {
                let Some(value) = stmt.named_children().find(|child| !is_trivia(*child)) else {
                    check.all_fresh = false;
                    return true;
                };
                check.saw_return = true;
                clear_bound_in(value, env);
                match self.expr_freshness(value, env) {
                    LocalFreshness::Fresh => {}
                    LocalFreshness::IfCallees(callees) => {
                        for callee in callees {
                            if !check.return_callees.contains(&callee) {
                                check.return_callees.push(callee);
                            }
                        }
                    }
                    LocalFreshness::NotFresh => check.all_fresh = false,
                }
                true
            }
            SynKind::RaiseStatement | SynKind::BreakStatement | SynKind::ContinueStatement => true,
            SynKind::IfStatement => self.walk_fresh_if(stmt, env, check),
            SynKind::ForStatement
            | SynKind::WhileStatement
            | SynKind::TryStatement
            | SynKind::WithStatement
            | SynKind::MatchStatement => {
                clear_bound_in(stmt, env);
                self.walk_fresh_nested_blocks(stmt, env, check);
                false
            }
            SynKind::Block => self.walk_fresh_block(stmt, env, check),
            _ => {
                clear_bound_in(stmt, env);
                false
            }
        }
    }

    fn walk_fresh_if(
        &self,
        stmt: PyNode<'t>,
        env: &mut FreshEnv<'t>,
        check: &mut ReturnCheck,
    ) -> bool {
        if let Some(cond) = stmt.field(SynField::Condition) {
            clear_bound_in(cond, env);
        }
        let mut live_envs = Vec::new();
        let mut has_else = false;
        let mut visit = |block: PyNode<'t>, base: &FreshEnv<'t>| {
            let mut branch = base.clone();
            if !self.walk_fresh_block(block, &mut branch, check) {
                live_envs.push(branch);
            }
        };
        if let Some(conseq) = stmt.field(SynField::Consequence) {
            visit(conseq, env);
        }
        for alt in stmt.field_children(SynField::Alternative) {
            match alt.kind() {
                SynKind::ElifClause => {
                    if let Some(cond) = alt.field(SynField::Condition) {
                        clear_bound_in(cond, env);
                    }
                    if let Some(conseq) = alt.field(SynField::Consequence) {
                        visit(conseq, env);
                    }
                }
                SynKind::ElseClause => {
                    has_else = true;
                    if let Some(body) = alt.field(SynField::Body) {
                        visit(body, env);
                    }
                }
                _ => {}
            }
        }
        if !has_else {
            live_envs.push(std::mem::take(env));
        }
        let Some(joined) = live_envs
            .into_iter()
            .reduce(|left, right| join_fresh_envs(&left, &right))
        else {
            return true;
        };
        *env = joined;
        false
    }

    fn walk_fresh_nested_blocks(
        &self,
        stmt: PyNode<'t>,
        env: &FreshEnv<'t>,
        check: &mut ReturnCheck,
    ) {
        let mut walk_copy = |block: PyNode<'t>| {
            let mut branch = env.clone();
            self.walk_fresh_block(block, &mut branch, check);
        };
        for child in stmt.named_children() {
            match child.kind() {
                SynKind::Block if stmt.kind() == SynKind::MatchStatement => {
                    for case in child.named_children() {
                        if let Some(conseq) = case.field(SynField::Consequence) {
                            walk_copy(conseq);
                        }
                    }
                }
                SynKind::Block => walk_copy(child),
                SynKind::ElseClause | SynKind::ExceptClause | SynKind::FinallyClause => {
                    if let Some(block) = child
                        .named_children()
                        .find(|part| part.kind() == SynKind::Block)
                    {
                        walk_copy(block);
                    }
                }
                _ => {}
            }
        }
    }

    fn eval_assignment(&self, node: PyNode<'t>, env: &mut FreshEnv<'t>) -> LocalFreshness {
        let Some(right) = node.field(SynField::Right) else {
            return LocalFreshness::NotFresh;
        };
        let state = if right.kind() == SynKind::Assignment {
            self.eval_assignment(right, env)
        } else {
            clear_bound_in(right, env);
            self.expr_freshness(right, env)
        };
        if let Some(left) = node.field(SynField::Left) {
            if left.kind() == SynKind::Identifier {
                set_fresh(env, left.text(), state.clone());
            } else {
                clear_bound_in(left, env);
            }
        }
        state
    }

    fn expr_freshness(&self, expr: PyNode<'t>, env: &FreshEnv<'t>) -> LocalFreshness {
        match expr.kind() {
            SynKind::ParenthesizedExpression => expr
                .named_children()
                .find(|child| !is_trivia(*child))
                .map_or(LocalFreshness::NotFresh, |inner| {
                    self.expr_freshness(inner, env)
                }),
            SynKind::List
            | SynKind::Dictionary
            | SynKind::Set
            | SynKind::ListComprehension
            | SynKind::DictionaryComprehension
            | SynKind::SetComprehension => LocalFreshness::Fresh,
            SynKind::BinaryOperator
                if expr
                    .field(SynField::Operator)
                    .is_some_and(|op| matches!(op.text(), "*" | "+" | "|")) =>
            {
                if expr
                    .named_children()
                    .any(|operand| self.expr_freshness(operand, env) == LocalFreshness::Fresh)
                {
                    LocalFreshness::Fresh
                } else {
                    LocalFreshness::NotFresh
                }
            }
            SynKind::Tuple => {
                if expr
                    .named_children()
                    .any(|part| self.expr_freshness(part, env) == LocalFreshness::Fresh)
                {
                    LocalFreshness::Fresh
                } else {
                    LocalFreshness::NotFresh
                }
            }
            SynKind::ConditionalExpression => {
                let mut parts = expr.named_children().filter(|child| !is_trivia(*child));
                match (parts.next(), parts.next(), parts.next()) {
                    (Some(body), Some(_cond), Some(orelse)) => self
                        .expr_freshness(body, env)
                        .join(self.expr_freshness(orelse, env)),
                    _ => LocalFreshness::NotFresh,
                }
            }
            SynKind::Identifier => env
                .get(expr.text())
                .cloned()
                .unwrap_or(LocalFreshness::NotFresh),
            SynKind::Call => {
                if let Some(callee) = self.local_def(expr) {
                    LocalFreshness::IfCallees(vec![callee])
                } else if called_method_name(expr).is_some_and(|name| {
                    name.starts_with(char::is_uppercase) || FRESH_ALLOCATORS.contains(&name)
                }) {
                    LocalFreshness::Fresh
                } else {
                    LocalFreshness::NotFresh
                }
            }
            _ => LocalFreshness::NotFresh,
        }
    }
}

fn is_trivia(node: PyNode<'_>) -> bool {
    matches!(node.kind(), SynKind::Comment | SynKind::LineContinuation)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LocalFreshness {
    Fresh,
    IfCallees(Vec<usize>),
    NotFresh,
}

impl LocalFreshness {
    fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::NotFresh, _) | (_, Self::NotFresh) => Self::NotFresh,
            (Self::Fresh, Self::Fresh) => Self::Fresh,
            (Self::Fresh, Self::IfCallees(callees)) | (Self::IfCallees(callees), Self::Fresh) => {
                Self::IfCallees(callees)
            }
            (Self::IfCallees(mut left), Self::IfCallees(right)) => {
                for callee in right {
                    if !left.contains(&callee) {
                        left.push(callee);
                    }
                }
                Self::IfCallees(left)
            }
        }
    }
}

type FreshEnv<'t> = HashMap<&'t str, LocalFreshness>;

fn join_fresh_envs<'t>(left: &FreshEnv<'t>, right: &FreshEnv<'t>) -> FreshEnv<'t> {
    let mut joined = FreshEnv::new();
    for (&name, left_state) in left {
        if let Some(right_state) = right.get(name) {
            let merged = left_state.clone().join(right_state.clone());
            if merged != LocalFreshness::NotFresh {
                joined.insert(name, merged);
            }
        }
    }
    joined
}

fn set_fresh<'t>(env: &mut FreshEnv<'t>, name: &'t str, state: LocalFreshness) {
    if state == LocalFreshness::NotFresh {
        env.remove(name);
    } else {
        env.insert(name, state);
    }
}

fn clear_bound_in(node: PyNode<'_>, env: &mut FreshEnv<'_>) {
    if env.is_empty() {
        return;
    }
    let mut stack = vec![node];
    while let Some(current) = stack.pop() {
        match current.kind() {
            SynKind::FunctionDefinition | SynKind::ClassDefinition => {
                if let Some(name) = current.field(SynField::Name) {
                    env.remove(name.text());
                }
            }
            SynKind::Lambda => {}
            SynKind::Identifier if is_bound(current) => {
                env.remove(current.text());
            }
            _ => stack.extend(current.children()),
        }
    }
}

struct ReturnCheck {
    saw_return: bool,
    all_fresh: bool,
    return_callees: Vec<usize>,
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
                        | SynKind::ForStatement => {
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
                        SynKind::ImportStatement | SynKind::ImportFromStatement => {
                            names.imports.extend(imports_of(child));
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

/// The comprehension clauses that bind names for `node`, which stands in their comprehension.
/// The first iterable of a comprehension runs outside it.
fn around_comprehensions(node: PyNode<'_>) -> impl Iterator<Item = PyNode<'_>> {
    node.ancestors()
        .take_while(|above| !matches!(above.kind(), SynKind::Block | SynKind::Module))
        .filter(|above| {
            matches!(
                above.kind(),
                SynKind::ListComprehension
                    | SynKind::DictionaryComprehension
                    | SynKind::SetComprehension
                    | SynKind::GeneratorExpression
            )
        })
        .flat_map(move |comprehension| {
            let clauses: Vec<_> = (comprehension.children())
                .filter(|child| child.kind() == SynKind::ForInClause)
                .collect();
            let outside = (clauses.first())
                .and_then(|clause| clause.field(SynField::Right))
                .is_some_and(|first| {
                    let (first, own) = (first.range(), node.range());
                    first.start <= own.start && own.end <= first.end
                });
            if outside { Vec::new() } else { clauses }
        })
}

fn binds_in_clause(clause: PyNode<'_>, name: &str) -> bool {
    let mut names = HashSet::new();
    if let Some(left) = clause.field(SynField::Left) {
        bound_targets(left, &mut names);
    }
    names.contains(name)
}

/// Whether a comprehension around `identifier` binds its name.
fn comprehension_binds(identifier: PyNode<'_>) -> bool {
    around_comprehensions(identifier).any(|clause| binds_in_clause(clause, identifier.text()))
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

#[derive(Default)]
struct ParamSlots<'t> {
    positional: HashMap<&'t str, usize>,
    keyword: HashSet<&'t str>,
}

/// Positional indices and accepted keyword names of a `parameters` node.
fn parameter_slots(params: PyNode<'_>) -> ParamSlots<'_> {
    let mut slots = ParamSlots::default();
    let has_pos_sep = params
        .children()
        .any(|child| child.kind() == SynKind::PositionalSeparator);
    let mut past_pos_sep = !has_pos_sep;
    let mut keyword_only = false;
    let mut pos = 0usize;
    let mut record = |name, keyword_only: bool, past_pos_sep: bool| {
        if !keyword_only {
            slots.positional.insert(name, pos);
            pos += 1;
        }
        if past_pos_sep {
            slots.keyword.insert(name);
        }
    };
    for child in params.children() {
        match child.kind() {
            SynKind::PositionalSeparator => past_pos_sep = true,
            SynKind::KeywordSeparator | SynKind::ListSplatPattern => keyword_only = true,
            SynKind::DictionarySplatPattern => {}
            SynKind::Identifier => record(child.text(), keyword_only, past_pos_sep),
            SynKind::DefaultParameter | SynKind::TypedDefaultParameter => {
                if let Some(name) = child.field(SynField::Name) {
                    record(name.text(), keyword_only, past_pos_sep);
                }
            }
            SynKind::TypedParameter => {
                if child
                    .children()
                    .any(|n| n.kind() == SynKind::ListSplatPattern)
                {
                    keyword_only = true;
                } else if child
                    .children()
                    .any(|n| n.kind() == SynKind::DictionarySplatPattern)
                {
                } else if let Some(ident) =
                    child.children().find(|n| n.kind() == SynKind::Identifier)
                {
                    record(ident.text(), keyword_only, past_pos_sep);
                }
            }
            _ => {}
        }
    }
    slots
}

fn parameter_names(params: PyNode<'_>) -> HashSet<&str> {
    params
        .dfs()
        .filter(|node| node.kind() == SynKind::Identifier && is_parameter_name(*node))
        .map(PyNode::text)
        .collect()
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
