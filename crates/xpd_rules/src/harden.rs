//! Static Python AST detectors for the `harden` rule pack.

use std::collections::{HashMap, HashSet};

use xpd_python::query::imports_of;
use xpd_python::{PyNode, SynField, SynKind};

/// A wait, a retry or a flaky test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub rule: &'static str,
    pub line: usize,
    pub message: &'static str,
}

/// What `node` says about waiting for something else, when it is a fixed wait or a retry.
fn wait(node: PyNode<'_>) -> Option<&'static str> {
    match node.kind() {
        SynKind::Call if sleeps(node) => {
            Some("This waits a fixed time for something else to finish.")
        }
        SynKind::Decorator => {
            let written = node.text().to_lowercase();
            (written.contains("retry") || written.contains("backoff"))
                .then_some("This runs the function again when it fails.")
        }
        _ => None,
    }
}

/// Whether `call` is `time.sleep(...)` or `asyncio.sleep(...)`, under either name.
fn sleeps(call: PyNode<'_>) -> bool {
    call.field(SynField::Function)
        .is_some_and(|function| matches!(function.text(), "time.sleep" | "sleep" | "asyncio.sleep"))
}

/// The first line of the innermost function around `line`, which is the test that holds it.
fn test_scope(root: PyNode<'_>, line: usize) -> usize {
    root.dfs()
        .filter(|node| {
            matches!(
                node.kind(),
                SynKind::FunctionDefinition | SynKind::DecoratedDefinition
            )
        })
        .filter(|node| (node.line()..=node.end_line()).contains(&line))
        .map(PyNode::line)
        .max()
        .unwrap_or(line)
}

/// What makes the code of the file `root` unreliable: a flaky call in a test file, and a fixed
/// wait or a retry in any other file. A test counts once for each kind of flaky call.
pub fn findings(root: PyNode<'_>, in_test: bool) -> Vec<Finding> {
    if in_test {
        return flaky_tests(root);
    }
    let mut lines = HashSet::new();
    root.dfs()
        .filter_map(|node| {
            let message = wait(node)?;
            lines.insert(node.line()).then(|| Finding {
                rule: "sleep-or-retry",
                line: node.line(),
                message,
            })
        })
        .collect()
}

fn flaky_tests(root: PyNode<'_>) -> Vec<Finding> {
    let imports: HashMap<&str, String> = root.dfs().flat_map(imports_of).collect();
    let qualified = |callee: PyNode<'_>| {
        let written = callee.text();
        let (head, rest) = written.split_once('.').unwrap_or((written, ""));
        match imports.get(head) {
            None => written.to_owned(),
            Some(module) if rest.is_empty() => module.clone(),
            Some(module) => format!("{module}.{rest}"),
        }
    };
    let called = |node: PyNode<'_>| {
        (node.kind() == SynKind::Call)
            .then(|| node.field(SynField::Function))
            .flatten()
            .map(&qualified)
    };
    let seeded = root.dfs().filter_map(&called).any(|name| {
        matches!(
            name.as_str(),
            "random.seed" | "numpy.random.seed" | "hypothesis.seed"
        )
    });
    let mut seen = HashSet::new();
    root.dfs()
        .filter_map(|node| {
            let flake = match node.kind() {
                SynKind::Decorator => reruns(node).then_some(Flake::Rerun),
                SynKind::Call if !seeded => nondeterministic_call(node, &called(node)?),
                _ => None,
            }?;
            seen.insert((flake, test_scope(root, node.line())))
                .then(|| Finding {
                    rule: "flaky-test-heuristic",
                    line: node.line(),
                    message: flake.message(),
                })
        })
        .collect()
}

/// Whether the decorator runs its test again after a failure.
fn reruns(decorator: PyNode<'_>) -> bool {
    let written = decorator.text().trim_start_matches('@');
    let path = written.split('(').next().unwrap_or(written).trim();
    matches!(
        path.rsplit('.').next(),
        Some("flaky" | "rerun" | "reruns" | "retry" | "backoff")
    )
}

/// Why a test can pass on one run and fail on the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Flake {
    Rerun,
    ClockRead,
    UnseededDraw,
}

impl Flake {
    fn message(self) -> &'static str {
        match self {
            Self::Rerun => "Rerun marker: this can run the test again after a failure.",
            Self::ClockRead => "Clock read: this test depends on the time of the run.",
            Self::UnseededDraw => {
                "Unseeded random draw: this test can receive different values on each run."
            }
        }
    }
}

fn nondeterministic_call(node: PyNode<'_>, name: &str) -> Option<Flake> {
    match name {
        "time.time"
        | "time.time_ns"
        | "time.monotonic"
        | "time.monotonic_ns"
        | "time.perf_counter"
        | "time.perf_counter_ns"
        | "datetime.now"
        | "datetime.today"
        | "datetime.utcnow"
        | "datetime.datetime.now"
        | "datetime.datetime.utcnow"
        | "datetime.datetime.today"
        | "datetime.date.today" => Some(Flake::ClockRead),
        "random.Random" | "numpy.random.default_rng" | "numpy.random.RandomState" => {
            let seeded = node
                .field(SynField::Arguments)?
                .named_children()
                .any(|arg| {
                    arg.field(SynField::Value).unwrap_or(arg).kind() != SynKind::NoneLiteral
                });
            (!seeded).then_some(Flake::UnseededDraw)
        }
        _ => {
            let random = name
                .strip_prefix("random.")
                .or_else(|| name.strip_prefix("numpy.random."))?;
            matches!(
                random,
                "random"
                    | "rand"
                    | "randn"
                    | "randint"
                    | "randrange"
                    | "choice"
                    | "choices"
                    | "sample"
                    | "shuffle"
                    | "uniform"
                    | "normal"
                    | "integers"
                    | "getrandbits"
            )
            .then_some(Flake::UnseededDraw)
        }
    }
}
