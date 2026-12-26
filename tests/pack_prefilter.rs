//! Regression tests for utility scoping in `src/pack_prefilter.rs`.

use std::collections::BTreeMap;

use serde_json::{Value, json};

#[expect(
    dead_code,
    reason = "pack_prefilter tests use pack_names only for is_generic_token"
)]
#[path = "../src/pack_names.rs"]
mod pack_names;
#[path = "../src/pack_prefilter.rs"]
mod pack_prefilter;

use pack_prefilter::{
    NodeDispatch, doc_dispatch_literal, doc_tokens_literal, extract_doc_dispatch,
    extract_doc_groups,
};

fn expected_groups(rows: &[&[&str]]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|row| row.iter().copied().map(str::to_owned).collect())
        .collect()
}

fn call_dispatch(names: &[&str]) -> NodeDispatch {
    NodeDispatch::Call(names.iter().copied().map(str::to_owned).collect())
}

#[test]
fn arch_fit_output_in_loop_resolves_pack_util_local_helper() {
    let rule_doc: Value =
        ast_grep_config::from_str(include_str!("../rules/arch/fit-output-in-loop.yml"))
            .expect("parse fit-output-in-loop.yml");
    let util_doc: Value =
        ast_grep_config::from_str(include_str!("../rules/arch/utils/arch-model.yml"))
            .expect("parse arch-model.yml");
    let pack_utils = BTreeMap::from([("arch-model".to_owned(), util_doc)]);

    let groups = extract_doc_groups(&rule_doc, &pack_utils);
    assert_eq!(
        groups,
        expected_groups(&[
            &[
                "ARCHInMean",
                "ARX",
                "ConstantMean",
                "HARX",
                "LS",
                "MAMean",
                "ZeroMean",
                "arch_model",
            ],
            &["fit"],
        ])
    );
    assert!(!groups.iter().all(|group| {
        group
            .iter()
            .all(|token| pack_names::is_generic_token(token))
    }));

    let tokens_lit = doc_tokens_literal(std::slice::from_ref(&rule_doc), &pack_utils);
    assert!(tokens_lit.contains("\"arch_model\""), "{tokens_lit}");
    assert_eq!(
        doc_dispatch_literal(std::slice::from_ref(&rule_doc), &pack_utils),
        "crate::rule::NodeDispatchRef::Any"
    );
}

#[test]
fn pack_util_uses_own_locals_and_never_leaks_caller_locals() {
    let pack_utils = BTreeMap::from([
        (
            "pack-with-local".to_owned(),
            json!({
                "id": "pack-with-local",
                "language": "python",
                "utils": {
                    "helper": { "kind": "call", "pattern": "pack_local_fn()" }
                },
                "rule": { "matches": "helper" }
            }),
        ),
        (
            "pack-without-local".to_owned(),
            json!({
                "id": "pack-without-local",
                "language": "python",
                "rule": { "matches": "helper" }
            }),
        ),
    ]);

    let doc_own = json!({
        "language": "python",
        "utils": {
            "helper": { "kind": "call", "pattern": "caller_local_fn()" }
        },
        "rule": { "matches": "pack-with-local" }
    });
    assert_eq!(
        extract_doc_groups(&doc_own, &pack_utils),
        expected_groups(&[&["pack_local_fn"]])
    );
    assert_eq!(
        extract_doc_dispatch(&doc_own, &pack_utils),
        call_dispatch(&["pack_local_fn"])
    );

    let doc_no_leak = json!({
        "language": "python",
        "utils": {
            "helper": { "kind": "call", "pattern": "caller_local_fn()" }
        },
        "rule": { "matches": "pack-without-local" }
    });
    assert!(extract_doc_groups(&doc_no_leak, &pack_utils).is_empty());
    assert_eq!(
        extract_doc_dispatch(&doc_no_leak, &pack_utils),
        NodeDispatch::Any
    );
}

#[test]
fn local_util_shadows_pack_util_of_same_name() {
    let pack_utils = BTreeMap::from([(
        "target".to_owned(),
        json!({
            "id": "target",
            "language": "python",
            "rule": { "kind": "call", "pattern": "global_target()" }
        }),
    )]);
    let doc = json!({
        "language": "python",
        "utils": {
            "target": { "kind": "call", "pattern": "local_target()" }
        },
        "rule": { "matches": "target" }
    });

    assert_eq!(
        extract_doc_groups(&doc, &pack_utils),
        expected_groups(&[&["local_target"]])
    );
    assert_eq!(
        extract_doc_dispatch(&doc, &pack_utils),
        call_dispatch(&["local_target"])
    );
}

#[test]
fn caller_constraints_do_not_leak_into_pack_util_captures() {
    let pack_utils = BTreeMap::from([
        (
            "unconstrained-call".to_owned(),
            json!({
                "id": "unconstrained-call",
                "language": "python",
                "rule": { "kind": "call", "pattern": "$F(1)" }
            }),
        ),
        (
            "constrained-call".to_owned(),
            json!({
                "id": "constrained-call",
                "language": "python",
                "rule": { "kind": "call", "pattern": "$F(1)" },
                "constraints": { "F": { "regex": "^util_fn$" } }
            }),
        ),
    ]);

    let doc_no_leak = json!({
        "language": "python",
        "constraints": { "F": { "regex": "^caller_fn$" } },
        "rule": { "matches": "unconstrained-call" }
    });
    assert!(extract_doc_groups(&doc_no_leak, &pack_utils).is_empty());
    assert_eq!(
        extract_doc_dispatch(&doc_no_leak, &pack_utils),
        NodeDispatch::Any
    );

    let doc_util_constraint = json!({
        "language": "python",
        "constraints": { "F": { "regex": "^caller_fn$" } },
        "rule": { "matches": "constrained-call" }
    });
    assert_eq!(
        extract_doc_groups(&doc_util_constraint, &pack_utils),
        expected_groups(&[&["util_fn"]])
    );
    assert_eq!(
        extract_doc_dispatch(&doc_util_constraint, &pack_utils),
        call_dispatch(&["util_fn"])
    );

    let doc_local_constraint = json!({
        "language": "python",
        "utils": {
            "local-call": { "kind": "call", "pattern": "$F(1)" }
        },
        "constraints": { "F": { "regex": "^caller_fn$" } },
        "rule": { "matches": "local-call" }
    });
    assert_eq!(
        extract_doc_groups(&doc_local_constraint, &pack_utils),
        expected_groups(&[&["caller_fn"]])
    );
    assert_eq!(
        extract_doc_dispatch(&doc_local_constraint, &pack_utils),
        call_dispatch(&["caller_fn"])
    );
}

#[test]
fn cycle_guard_stops_cycles_without_blocking_same_name_locals_in_distinct_scopes() {
    let pack_utils = BTreeMap::from([
        (
            "pack-wrapper".to_owned(),
            json!({
                "id": "pack-wrapper",
                "language": "python",
                "utils": {
                    "step": { "kind": "call", "pattern": "inner_step()" }
                },
                "rule": { "matches": "step" }
            }),
        ),
        (
            "cycle-a".to_owned(),
            json!({
                "id": "cycle-a",
                "language": "python",
                "rule": { "matches": "cycle-b" }
            }),
        ),
        (
            "cycle-b".to_owned(),
            json!({
                "id": "cycle-b",
                "language": "python",
                "rule": { "matches": "cycle-a" }
            }),
        ),
        (
            "shadowed-cycle".to_owned(),
            json!({
                "id": "shadowed-cycle",
                "language": "python",
                "rule": { "kind": "call", "pattern": "global_fallback()" }
            }),
        ),
    ]);

    let doc_distinct = json!({
        "language": "python",
        "utils": {
            "step": { "matches": "pack-wrapper" }
        },
        "rule": { "matches": "step" }
    });
    assert_eq!(
        extract_doc_groups(&doc_distinct, &pack_utils),
        expected_groups(&[&["inner_step"]])
    );
    assert_eq!(
        extract_doc_dispatch(&doc_distinct, &pack_utils),
        call_dispatch(&["inner_step"])
    );

    let doc_cycle = json!({
        "language": "python",
        "rule": { "matches": "cycle-a" }
    });
    assert!(extract_doc_groups(&doc_cycle, &pack_utils).is_empty());
    assert_eq!(
        extract_doc_dispatch(&doc_cycle, &pack_utils),
        NodeDispatch::Any
    );

    let doc_shadowed_cycle = json!({
        "language": "python",
        "utils": {
            "shadowed-cycle": { "matches": "shadowed-cycle" }
        },
        "rule": { "matches": "shadowed-cycle" }
    });
    assert!(extract_doc_groups(&doc_shadowed_cycle, &pack_utils).is_empty());
    assert_eq!(
        extract_doc_dispatch(&doc_shadowed_cycle, &pack_utils),
        NodeDispatch::Any
    );
}

#[test]
fn raw_rule_maps_and_parameterized_pack_utils_behave_conservatively() {
    let pack_utils = BTreeMap::from([
        (
            "raw-util".to_owned(),
            json!({
                "kind": "call",
                "pattern": "raw_helper($M)"
            }),
        ),
        (
            "param-util".to_owned(),
            json!({
                "id": "param-util",
                "language": "python",
                "arguments": ["TARGET"],
                "rule": { "kind": "call", "pattern": "param_only()" }
            }),
        ),
    ]);

    let doc_raw = json!({
        "language": "python",
        "constraints": { "M": { "regex": "^leaked_arg$" } },
        "rule": { "matches": "raw-util" }
    });
    assert_eq!(
        extract_doc_groups(&doc_raw, &pack_utils),
        expected_groups(&[&["raw_helper"]])
    );
    assert_eq!(
        extract_doc_dispatch(&doc_raw, &pack_utils),
        call_dispatch(&["raw_helper"])
    );

    let doc_param = json!({
        "language": "python",
        "rule": { "matches": "param-util" }
    });
    assert!(extract_doc_groups(&doc_param, &pack_utils).is_empty());
    assert_eq!(
        extract_doc_dispatch(&doc_param, &pack_utils),
        NodeDispatch::Any
    );
}
