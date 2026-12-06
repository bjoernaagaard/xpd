//! xpd is an opinionated linter for Python library habits that give slow or wrong results, for
//! humans and coding agents. Each library gets one rule pack under `rules/`.

mod audit;
mod author;
mod bloat;
mod cases;
mod catalog;
mod category;
mod check;
mod check_cache;
mod cli;
mod commands;
mod data_prep;
mod discover;
mod docs;
pub mod doctor;
mod dspy;
mod embed;
mod feature_engineering;
mod fix_driver;
mod fix_safety;
mod frames;
mod git;
mod graph;
mod graph_diagnostic;
mod harden;
mod hook;
mod imports;
mod index;
mod javascript;
mod journal;
mod key_guarantees;
mod ledger;
mod lsp;
mod math_opt;
mod mcp;
mod modeling;
mod names;
mod native_code;
mod nodes;
mod optimize;
mod outline;
mod output;
mod pack;
mod pack_names;
#[doc(hidden)]
pub mod pack_prefilter;
#[doc(hidden)]
pub mod pack_tools;
#[doc(hidden)]
pub mod pack_admission {
    pub use crate::pack::{
        EmbeddedRuleDocFact, embedded_rule_doc_facts, python_pack_matches_on_line,
        scan_sample_for_rule,
    };
}
#[doc(hidden)]
pub mod timing_judge {
    pub use crate::ledger::gate_judge::{TimingVerdict, judge_timing_json};
}
mod package_check;
mod preprocessing_coverage;
mod present;
mod presentation;
mod private;
mod project;
mod query;
mod quest;
mod recipe;
mod reference_rules;
mod report;
mod review;
mod rewrite;
mod rule;
mod rule_id;
mod rusqlite_provider;
mod scan;
mod search;
mod settings;
mod severity;
mod skills;
mod source;
mod steps;
mod style;
mod suppression;
mod syntax;
mod time_series;
mod toml;
mod untangle;
mod venv;
mod verify_fixes;
mod version;
mod workflow_role;
mod workflow_roles;
mod workspace;
mod workspace_rules;

pub use cli::run;
