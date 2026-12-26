//! xpd is an opinionated linter for Python library habits that give slow or wrong results, for
//! humans and coding agents. Each library gets one rule pack under `rules/`.

#[expect(dead_code, reason = "pending owner-confirmed deletion")]
mod arrays;
mod audit;
mod bloat;
mod catalog;
mod category;
mod check;
mod check_cache;
mod cli;
mod codemod;
mod commands;
mod detection;
mod discover;
mod embed;
mod fix_driver;
mod fix_plan;
mod fix_safety;
mod fix_spec;
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
mod frames;
mod git;
mod harden;
mod imports;
mod index;
mod javascript;
mod journal;
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
mod key_guarantees;
mod local_index;
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
mod lookalikes;
mod lsp;
mod map;
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
mod math_opt_static;
mod mcp;
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
mod mock_echo;
mod model_checks;
mod names;
mod native_code;
mod optimize;
mod output;
mod pack;
mod pack_names;
#[doc(hidden)]
pub mod pack_tools;
#[doc(hidden)]
pub mod pack_admission {
    pub use crate::pack::{
        EmbeddedRuleDocFact, embedded_package_check_ids, embedded_rule_doc_facts,
        package_check_severity,
    };
    pub use crate::pack_tools::scan_sample_for_rule;
}
mod dependency_use;
mod package_check;
mod preprocessing_coverage;
mod private;
mod project;
mod python_ast;
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
mod python_effects;
mod python_outline;
mod recipe;
mod recursion_shape;
mod reference_rules;
mod repo_tree;
mod report;
mod return_identity;
mod review;
mod rewrite;
mod rule;
mod rule_id;
mod scan;
mod search;
mod service;
mod settings;
mod severity;
mod source;
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
mod steps;
mod style;
mod suppression;
mod syntax;
mod text_edit;
mod toml;
mod untangle;
mod venv;
#[doc(hidden)]
pub mod verify_fixes;
mod version;
mod workflow_id;
mod workflow_role;
mod workflow_roles;
mod workspace;
mod workspace_rules;
mod zones;

pub use cli::run;
