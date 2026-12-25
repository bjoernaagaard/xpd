//! Where a finding points, by file, line and column.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Where in a file an issue starts. Lines and columns count from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Position {
    pub line: usize,
    pub column: usize,
}

/// One secondary file location related to a finding, such as the other modules in an import cycle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedLocation {
    pub file: PathBuf,
    pub position: Option<Position>,
    pub message: String,
}
