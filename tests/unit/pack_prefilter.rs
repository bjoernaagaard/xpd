//! Regression tests for utility scoping in `src/pack_prefilter.rs`.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::{
    NodeDispatch, doc_dispatch_literal, doc_tokens_literal, extract_doc_dispatch,
    extract_doc_groups,
};
use crate::pack_names::is_generic_token;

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
        ast_grep_config::from_str(include_str!("../../rules/arch/fit-output-in-loop.yml"))
            .expect("parse fit-output-in-loop.yml");
    let util_doc: Value =
        ast_grep_config::from_str(include_str!("../../rules/arch/utils/arch-model.yml"))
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
    assert!(
        !groups
            .iter()
            .all(|group| group.iter().all(|token| is_generic_token(token)))
    );

    let tokens_lit = doc_tokens_literal(std::slice::from_ref(&rule_doc), &pack_utils);
    assert!(tokens_lit.contains("\"arch_model\""), "{tokens_lit}");
    assert_eq!(
        doc_dispatch_literal(std::slice::from_ref(&rule_doc), &pack_utils),
        "crate::rule::NodeDispatchRef::Any"
    );
}

#[test]
fn coreforecast_indptr_missing_zero_resolves_parameterized_pack_util_body() {
    let rule_docs: Vec<Value> = ast_grep_config::from_multiple(include_str!(
        "../../rules/coreforecast/indptr-missing-zero.yml"
    ))
    .expect("parse indptr-missing-zero.yml");
    assert_eq!(rule_docs.len(), 2);
    let util_doc: Value = ast_grep_config::from_str(include_str!(
        "../../rules/coreforecast/utils/bad-offsets-args.yml"
    ))
    .expect("parse bad-offsets-args.yml");
    let pack_utils = BTreeMap::from([("bad-offsets-args".to_owned(), util_doc)]);

    for doc in &rule_docs {
        let groups = extract_doc_groups(doc, &pack_utils);
        assert_eq!(groups, expected_groups(&[&["array"]]));
        assert!(
            !groups
                .iter()
                .all(|group| group.iter().all(|token| is_generic_token(token)))
        );
    }

    assert_eq!(
        doc_tokens_literal(&rule_docs, &pack_utils),
        "&[&[\"array\"]], &[&[\"array\"]]"
    );
    assert_eq!(
        doc_dispatch_literal(&rule_docs, &pack_utils),
        "crate::rule::NodeDispatchRef::Any, crate::rule::NodeDispatchRef::Any"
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

#[test]
fn parameterized_pack_util_shadows_formal_params_and_preserves_conservatism() {
    let pack_utils = BTreeMap::from([
        (
            "CONSTRUCTOR".to_owned(),
            json!({
                "id": "CONSTRUCTOR",
                "language": "python",
                "rule": { "kind": "call", "pattern": "colliding_global()" }
            }),
        ),
        (
            "wrapper-global".to_owned(),
            json!({
                "id": "wrapper-global",
                "language": "python",
                "rule": { "matches": "CONSTRUCTOR" }
            }),
        ),
        (
            "param-util".to_owned(),
            json!({
                "id": "param-util",
                "language": "python",
                "arguments": ["CONSTRUCTOR", "UNUSED"],
                "utils": {
                    "inner": { "matches": "CONSTRUCTOR" }
                },
                "rule": {
                    "all": [
                        { "has": { "field": "function", "regex": "^required_body$" } },
                        { "inside": { "matches": "inner" } },
                        {
                            "any": [
                                { "matches": "CONSTRUCTOR" },
                                { "kind": "identifier" }
                            ]
                        }
                    ]
                }
            }),
        ),
        (
            "param-with-own-constraint".to_owned(),
            json!({
                "id": "param-with-own-constraint",
                "language": "python",
                "arguments": ["TARGET"],
                "constraints": { "F": { "regex": "^callee_constrained$" } },
                "rule": {
                    "all": [
                        { "kind": "call", "pattern": "$F()" },
                        { "matches": "TARGET" }
                    ]
                }
            }),
        ),
        (
            "calls-global-constructor".to_owned(),
            json!({
                "id": "calls-global-constructor",
                "language": "python",
                "arguments": ["CONSTRUCTOR"],
                "rule": { "matches": "wrapper-global" }
            }),
        ),
        (
            "param-cycle-a".to_owned(),
            json!({
                "id": "param-cycle-a",
                "language": "python",
                "arguments": ["X"],
                "rule": {
                    "matches": {
                        "param-cycle-b": { "X": { "matches": "X" } }
                    }
                }
            }),
        ),
        (
            "param-cycle-b".to_owned(),
            json!({
                "id": "param-cycle-b",
                "language": "python",
                "arguments": ["X"],
                "rule": {
                    "matches": {
                        "param-cycle-a": { "X": { "matches": "X" } }
                    }
                }
            }),
        ),
    ]);

    let doc_collision_and_optional = json!({
        "language": "python",
        "constraints": { "C": { "regex": "^caller_constraint_tok$" } },
        "rule": {
            "matches": {
                "param-util": {
                    "CONSTRUCTOR": { "pattern": "$C", "regex": "^optional_arg_tok$" },
                    "UNUSED": { "regex": "^unused_arg_tok$" }
                }
            }
        }
    });
    assert_eq!(
        extract_doc_groups(&doc_collision_and_optional, &pack_utils),
        expected_groups(&[&["required_body"]])
    );
    assert_eq!(
        extract_doc_dispatch(&doc_collision_and_optional, &pack_utils),
        NodeDispatch::Any
    );

    let doc_own_constraint = json!({
        "language": "python",
        "constraints": { "F": { "regex": "^caller_fn$" } },
        "rule": {
            "matches": {
                "param-with-own-constraint": {
                    "TARGET": { "regex": "^arg_tok$" }
                }
            }
        }
    });
    assert_eq!(
        extract_doc_groups(&doc_own_constraint, &pack_utils),
        expected_groups(&[&["callee_constrained"]])
    );

    let doc_mismatched_args = json!({
        "language": "python",
        "rule": {
            "all": [
                { "matches": { "param-with-own-constraint": { "WRONG": { "regex": "^arg_tok$" } } } },
                { "matches": { "param-with-own-constraint": { "TARGET": "not_an_object" } } },
                { "matches": { "param-util": { "CONSTRUCTOR": { "pattern": "$C" } } } }
            ]
        }
    });
    assert!(extract_doc_groups(&doc_mismatched_args, &pack_utils).is_empty());

    let doc_global_callee_scope = json!({
        "language": "python",
        "rule": {
            "matches": {
                "calls-global-constructor": {
                    "CONSTRUCTOR": { "pattern": "$X" }
                }
            }
        }
    });
    assert_eq!(
        extract_doc_groups(&doc_global_callee_scope, &pack_utils),
        expected_groups(&[&["colliding_global"]])
    );

    let doc_cycle = json!({
        "language": "python",
        "rule": {
            "matches": {
                "param-cycle-a": {
                    "X": { "regex": "^never_required$" }
                }
            }
        }
    });
    assert!(extract_doc_groups(&doc_cycle, &pack_utils).is_empty());
}
