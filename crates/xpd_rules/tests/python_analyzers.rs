//! What the analyzers report in small Python files, and the closest code that they leave alone.

use std::path::Path;

use xpd_facts::FactsHost;
use xpd_facts::calls::CallEffects;
use xpd_python::{PyNode, SynKind, SyntaxView};
use xpd_rules::math_opt::Check;
use xpd_rules::{bloat, harden, mock_echo, optimize, steps};

fn on_root<T>(source: &str, question: impl for<'t> FnOnce(PyNode<'t>) -> T) -> T {
    let view = SyntaxView::parse(source);
    assert_eq!(view.error_count(), 0, "{source}");
    question(view.root(source))
}

fn optimized(source: &str) -> Vec<(&'static str, Vec<usize>)> {
    on_root(source, |root| {
        (optimize::findings(&CallEffects::of(root)).into_iter())
            .map(|found| (found.rule, found.lines))
            .collect()
    })
}

#[test]
fn a_call_with_the_same_answer_is_made_once() {
    for (label, source, expected) in [
        (
            "nothing changes between the calls",
            "def f(xs):\n    a = score(xs) + 1\n    return a * score(xs)\ndef score(xs):\n    return sum(xs) / len(xs)\n",
            vec![("repeated-call", vec![2, 3])],
        ),
        (
            "an argument is written in between",
            "def f(xs):\n    a = score(xs) + 1\n    xs = xs[1:]\n    return a * score(xs)\ndef score(xs):\n    return sum(xs) / len(xs)\n",
            vec![],
        ),
        (
            "only one branch runs",
            "def f(xs, up):\n    if up:\n        return score(xs) + 1\n    else:\n        return score(xs) - 1\ndef score(xs):\n    return sum(xs) / len(xs)\n",
            vec![],
        ),
        (
            "the conditions rule each other out",
            "def f(xs, kind):\n    if kind == 'a':\n        print(score(xs) + 1)\n    if kind == 'b':\n        print(score(xs) - 1)\ndef score(xs):\n    return sum(xs) / len(xs)\n",
            vec![],
        ),
        (
            "the call draws a number",
            "import random\ndef f():\n    return random.random() + random.random()\n",
            vec![],
        ),
    ] {
        assert_eq!(optimized(source), expected, "{label}");
    }
}

#[test]
fn a_mask_is_built_once() {
    for (label, source, expected) in [
        (
            "the frame stays the same",
            "def f(df):\n    a = df[df['x'] > 1].sum()\n    b = df[df['x'] > 1].mean()\n    return a, b\n",
            vec![("repeated-mask", vec![2, 3])],
        ),
        (
            "the frame gets another column in between",
            "def f(df):\n    a = df[df['x'] > 1].sum()\n    df['x'] = 0\n    b = df[df['x'] > 1].mean()\n    return a, b\n",
            vec![],
        ),
    ] {
        assert_eq!(optimized(source), expected, "{label}");
    }
}

#[test]
fn work_that_no_pass_changes_leaves_the_loop() {
    for (label, source, expected) in [
        (
            "the argument comes from outside",
            "def f(rows, base):\n    for row in rows:\n        print(row * score(base))\ndef score(xs):\n    return sum(xs) / len(xs)\n",
            vec![("loop-invariant-call", vec![3])],
        ),
        (
            "the argument is the row",
            "def f(rows):\n    for row in rows:\n        print(score(row))\ndef score(xs):\n    return sum(xs) / len(xs)\n",
            vec![],
        ),
        (
            "the loop changes the argument",
            "def f(rows, base):\n    for row in rows:\n        base.append(row)\n        print(score(base))\ndef score(xs):\n    return sum(xs) / len(xs)\n",
            vec![],
        ),
    ] {
        assert_eq!(optimized(source), expected, "{label}");
    }
}

#[test]
fn one_element_needs_no_sorted_copy() {
    for (source, expected) in [
        (
            "def f(xs):\n    return sorted(xs)[0]\n",
            vec![("materialized-for-one", vec![2])],
        ),
        ("def f(xs):\n    return sorted(xs)[:3]\n", vec![]),
    ] {
        assert_eq!(optimized(source), expected, "{source}");
    }
}

#[test]
fn a_list_is_no_set() {
    for (label, source, expected) in [
        (
            "a list",
            "def f(rows):\n    allowed = [row.key for row in rows]\n    return [row for row in rows if row in allowed]\n",
            vec![("linear-scan-in-loop", vec![3])],
        ),
        (
            "a set",
            "def f(rows):\n    allowed = {row.key for row in rows}\n    return [row for row in rows if row in allowed]\n",
            vec![],
        ),
    ] {
        assert_eq!(optimized(source), expected, "{label}");
    }
}

#[test]
fn waits_count_in_code_and_flakes_in_tests() {
    let found = |source: &str, in_test: bool| {
        on_root(source, |root| {
            (harden::findings(root, in_test).into_iter())
                .map(|found| (found.rule, found.line))
                .collect::<Vec<_>>()
        })
    };
    for (source, in_code, in_test) in [
        (
            "import time\ntime.sleep(3)\n",
            vec![("sleep-or-retry", 2)],
            vec![],
        ),
        (
            "@retry(times=3)\ndef test_f():\n    pass\n",
            vec![("sleep-or-retry", 1)],
            vec![("flaky-test-heuristic", 1)],
        ),
        (
            "from datetime import datetime\ndef test_f():\n    a = datetime.now()\n    b = datetime.now()\n",
            vec![],
            vec![("flaky-test-heuristic", 3)],
        ),
        (
            "import random\ndef test_f():\n    assert random.random() < 1\n",
            vec![],
            vec![("flaky-test-heuristic", 3)],
        ),
        (
            "import random\nrandom.seed(1)\ndef test_f():\n    assert random.random() < 1\n",
            vec![],
            vec![],
        ),
        ("def f(clock):\n    clock.sleep(3)\n", vec![], vec![]),
    ] {
        assert_eq!(found(source, false), in_code, "{source}");
        assert_eq!(found(source, true), in_test, "{source}");
    }
}

#[test]
fn blocks_that_differ_in_one_name_are_a_loop() {
    let message = |source: &str| {
        on_root(source, |root| {
            let function = (root.dfs()).find(|node| node.kind() == SynKind::FunctionDefinition);
            bloat::repeated_block_message(function.expect("a function"))
        })
    };
    let block = |name: &str, key: &str| {
        format!(
            "    {name}_load = frame['{key}_load'].sum()\n    out['{key}_load'] = {name}_load / total\n"
        )
    };
    let repeated = format!(
        "def f(frame, out, total):\n{}{}{}",
        block("north", "north"),
        block("south", "south"),
        block("east", "east")
    );
    let found = message(&repeated).expect("three blocks");
    assert!(
        found.starts_with("This function repeats 3 structurally identical 2-statement blocks that differ only in `north`, `south`, `east`."),
        "{found}"
    );
    let twice = format!(
        "def f(frame, out, total):\n{}{}",
        block("north", "north"),
        block("south", "south")
    );
    assert_eq!(message(&twice), None);
}

#[test]
fn a_class_does_more_than_hold_defaults_or_functions() {
    let subclass = |source: &str| on_root(source, bloat::default_only_subclass_findings).len();
    let namespace =
        |source: &str| on_root(source, bloat::staticmethod_namespace_class_findings).len();
    for (source, expected) in [
        ("class Fast(Solver):\n    rate = 3\n", 1),
        (
            "class Fast(Solver):\n    def __init__(self):\n        super().__init__(rate=3)\n",
            1,
        ),
        (
            "class Fast(Solver):\n    rate = 3\n    def run(self):\n        return self.rate\n",
            0,
        ),
        ("class Fast(Exception):\n    rate = 3\n", 0),
        ("@register\nclass Fast(Solver):\n    rate = 3\n", 0),
    ] {
        assert_eq!(subclass(source), expected, "{source}");
    }
    let one = "    @staticmethod\n    def a(x):\n        return x\n";
    let two = "    @staticmethod\n    def b(x):\n        return -x\n";
    for (source, expected) in [
        (format!("class Tools:\n{one}{two}"), 1),
        (format!("class Tools:\n{one}"), 0),
        (format!("class Tools:\n{one}{two}    size = 1\n"), 0),
        (format!("class Tools(Protocol):\n{one}{two}"), 0),
    ] {
        assert_eq!(namespace(&source), expected, "{source}");
    }
}

#[test]
fn a_mock_that_answers_the_assertion_tests_nothing() {
    let lines = |body: &str| {
        let source =
            format!("from unittest.mock import Mock\ndef test_price():\n    price = Mock({body}\n");
        on_root(&source, |root| {
            (mock_echo::mock_return_echo_findings(root).into_iter())
                .map(|(line, ..)| line)
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(lines("return_value=80)\n    assert price(100) == 80"), [2]);
    for other in [
        "return_value=80)\n    assert price(100) != 90",
        "return_value=80)\n    assert total(price, 100) == 90",
        "return_value=80, side_effect=double)\n    assert price(100) == 80",
        "return_value=80)\n    price.reset_mock()\n    assert price(100) == 80",
    ] {
        assert!(lines(other).is_empty(), "{other}");
    }
}

#[test]
fn steps_run_after_the_steps_they_read() {
    let ordered = |report: &str| {
        let source = format!(
            "def add_cost(frame):\n    cost = pd.DataFrame(index=frame.index).assign(cost=frame['fuel'] * 2)\n    return frame.join(cost)\n\
             def add_margin(frame):\n    return frame.assign(margin=frame['price'] - frame['cost'])\n\
             def add_other(frame):\n    cost = pd.DataFrame(index=frame.index).assign(cost=frame['fuel'] * 3)\n    return frame.join(cost)\n\
             def report(frame):\n    return frame{report}\n"
        );
        on_root(&source, |root| {
            (steps::read_parsed(root).into_iter())
                .flat_map(|pipeline| pipeline.findings)
                .map(|found| (found.rule.rule_name(), found.message))
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(ordered(".pipe(add_cost).pipe(add_margin)"), []);
    let late = ordered(".pipe(add_margin).pipe(add_cost)");
    assert_eq!(late.len(), 1);
    assert_eq!(late[0].0, "step-reads-later-column");
    assert!(late[0].1.starts_with(
        "add_margin() reads the column cost, which add_cost() adds later in report()."
    ));
    let twice = ordered(".pipe(add_cost).pipe(add_other)");
    assert_eq!(twice.len(), 1);
    assert_eq!(twice[0].0, "step-joins-existing-column");
}

#[test]
fn a_check_follows_the_names_of_an_optimization_problem() {
    let host = FactsHost::new(Path::new("/"));
    let holds = |package: &str, rule: &str, matched: &str, body: &str| {
        let source = format!(
            "import cvxpy as cp\nfrom skfolio.optimization import MeanRisk\n\
             from sklearn.model_selection import train_test_split\ndef f(returns):\n{body}"
        );
        let facts = host.file(None, &source);
        let start = source.find(matched).expect("the body holds the match");
        on_root(&source, |root| {
            let check = Check::of(package, rule).expect("the rule has a check");
            (root.spanning(&(start..start + matched.len()))).any(|node| check.holds(node, &facts))
        })
    };
    let objective = |solve: &str| {
        format!(
            "    x = cp.Variable()\n    p = cp.Problem(cp.Minimize(cp.sqrt(x)))\n    p.solve({solve})\n"
        )
    };
    for (solve, expected) in [("", true), ("qcp=True", false)] {
        let found = holds("cvxpy", "non-dcp-problem", "cp.sqrt(x)", &objective(solve));
        assert_eq!(found, expected, "{solve}");
    }
    for (after, expected) in [
        ("    return p.value\n", true),
        ("    return x.value\n", true),
        (
            "    assert p.status == 'optimal'\n    return p.value\n",
            false,
        ),
    ] {
        let body = format!("{}{after}", objective(""));
        let found = holds("cvxpy", "unchecked-solver-status", "p.solve()", &body);
        assert_eq!(found, expected, "{after}");
    }
    for (unit, expected) in [("EUR", true), ("USD", false)] {
        let body = format!(
            "    a = cp.Variable(name='a [USD]')\n    b = cp.Parameter(name='b [{unit}]')\n    return cp.Problem(cp.Minimize(a), [a <= b])\n"
        );
        let found = holds("cvxpy", "constraint-unit-mismatch", "a <= b", &body);
        assert_eq!(found, expected, "{unit}");
    }
    for (data, expected) in [("returns", true), ("train", false)] {
        let body = format!(
            "    train, test = train_test_split(returns)\n    model = MeanRisk().fit({data})\n    train, test = train_test_split(returns)\n    return model.predict(test)\n"
        );
        let matched = format!("MeanRisk().fit({data})");
        let found = holds("skfolio", "skfolio-fit-on-holdout", &matched, &body);
        assert_eq!(found, expected, "{data}");
    }
    assert_eq!(Check::of("cvxpy", "star-matmul"), None);
}
