//! What the metavariables hold while a document runs.

use xpd_rule_ir::CaptureId;

/// A scope of metavariables. Utilities and their arguments have their own.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ScopeId(u32);

/// The node, or run of siblings, that a metavariable holds.
#[derive(Clone, Copy)]
pub(crate) struct Binding {
    scope: ScopeId,
    pub(crate) capture: CaptureId,
    pub(crate) value: Value,
}

#[derive(Clone, Copy)]
pub(crate) enum Value {
    One(u32),
    /// `count` siblings from `first` on.
    Many {
        first: u32,
        count: u32,
    },
}

/// The bindings of every open scope in the order that they were made, so that a failed test can
/// take back its own. A later binding of a metavariable hides an earlier one.
#[derive(Default)]
pub(crate) struct Env {
    bindings: Vec<Binding>,
    /// The scope that holds the arguments of each scope.
    arguments: Vec<Option<ScopeId>>,
    current: u32,
}

/// A point to go back to.
#[derive(Clone, Copy)]
pub(crate) struct Mark(usize);

/// What [`Env::enter`] replaced.
#[derive(Clone, Copy)]
pub(crate) struct Entered {
    scopes: usize,
    outer: u32,
    mark: Mark,
}

impl Env {
    pub(crate) fn reset(&mut self) {
        self.bindings.clear();
        self.arguments.clear();
        self.arguments.push(None);
        self.current = 0;
    }

    pub(crate) fn mark(&self) -> Mark {
        Mark(self.bindings.len())
    }

    pub(crate) fn undo(&mut self, mark: Mark) {
        self.bindings.truncate(mark.0);
    }

    pub(crate) fn current(&self) -> ScopeId {
        ScopeId(self.current)
    }

    /// The scope of the arguments that the current scope was called with.
    pub(crate) fn argument_scope(&self) -> Option<ScopeId> {
        self.arguments[self.current as usize]
    }

    pub(crate) fn switch(&mut self, scope: ScopeId) -> ScopeId {
        ScopeId(std::mem::replace(&mut self.current, scope.0))
    }

    fn open(&mut self, arguments: Option<ScopeId>) -> ScopeId {
        self.arguments.push(arguments);
        ScopeId(u32::try_from(self.arguments.len() - 1).unwrap_or(u32::MAX))
    }

    /// Makes a new scope current. With `arguments`, it gets a scope for its arguments, which are
    /// written in the terms of the current scope.
    pub(crate) fn enter(&mut self, arguments: bool) -> Entered {
        let entered = Entered {
            scopes: self.arguments.len(),
            outer: self.current,
            mark: self.mark(),
        };
        let arguments = arguments.then(|| self.open(self.argument_scope()));
        self.current = self.open(arguments).0;
        entered
    }

    /// Goes back to the scope before [`Env::enter`] and forgets the bindings of the new ones.
    pub(crate) fn leave(&mut self, entered: Entered) {
        let kept = u32::try_from(entered.scopes).unwrap_or(u32::MAX);
        self.arguments.truncate(entered.scopes);
        self.current = entered.outer;
        self.retain(entered.mark, |binding| binding.scope.0 < kept);
    }

    pub(crate) fn mark_of(entered: Entered) -> Mark {
        entered.mark
    }

    fn retain(&mut self, mark: Mark, keep: impl Fn(&Binding) -> bool) {
        let mut end = mark.0;
        for at in mark.0..self.bindings.len() {
            if keep(&self.bindings[at]) {
                self.bindings[end] = self.bindings[at];
                end += 1;
            }
        }
        self.bindings.truncate(end);
    }

    /// Forgets the bindings since `mark` that `scope` has for metavariables outside `exports`.
    pub(crate) fn export_only(&mut self, scope: ScopeId, mark: Mark, exports: &[CaptureId]) {
        self.retain(mark, |binding| {
            binding.scope != scope || exports.contains(&binding.capture)
        });
    }

    pub(crate) fn bind(&mut self, capture: CaptureId, value: Value) {
        self.bindings.push(Binding {
            scope: self.current(),
            capture,
            value,
        });
    }

    fn values(&self, scope: ScopeId, capture: CaptureId) -> impl Iterator<Item = Value> + '_ {
        self.bindings
            .iter()
            .rev()
            .filter(move |binding| binding.scope == scope && binding.capture == capture)
            .map(|binding| binding.value)
    }

    /// The node that a metavariable such as `$A` holds in `scope`.
    pub(crate) fn one(&self, scope: ScopeId, capture: CaptureId) -> Option<u32> {
        self.values(scope, capture).find_map(|value| match value {
            Value::One(node) => Some(node),
            Value::Many { .. } => None,
        })
    }

    /// The first node and the number of nodes that a metavariable such as `$$$A` holds in `scope`.
    pub(crate) fn many(&self, scope: ScopeId, capture: CaptureId) -> Option<(u32, u32)> {
        self.values(scope, capture).find_map(|value| match value {
            Value::One(_) => None,
            Value::Many { first, count } => Some((first, count)),
        })
    }

    /// The bindings of the outermost scope, the latest first.
    pub(crate) fn outermost(&self) -> impl Iterator<Item = &Binding> {
        self.bindings
            .iter()
            .rev()
            .filter(|binding| binding.scope == ScopeId(0))
    }
}
