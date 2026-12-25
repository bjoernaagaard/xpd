//! Reads rule files as ast-grep does.

use serde_json::Value;
use serde_saphyr::{MergeKeyPolicy, NonFiniteFloatPolicy, Options, from_multiple_with_options};

pub use serde_saphyr::Error as YamlError;

/// The documents of a rule file. Empty documents are left out.
pub fn parse_documents(yaml: &str) -> Result<Vec<Value>, YamlError> {
    let mut options = Options::default();
    options.strict_booleans = true;
    options.merge_keys = MergeKeyPolicy::AsOrdinary;
    options.non_finite_float_policy = NonFiniteFloatPolicy::PassThrough;
    options.reject_unsupported_tags = true;
    if let Some(budget) = &mut options.budget {
        budget.max_documents = usize::MAX;
        budget.max_nodes = usize::MAX;
        budget.max_events = usize::MAX;
    }
    from_multiple_with_options(yaml, options)
}
