//! Fixes: how xpd changes code.
//!
//! A fixer collects edits from the [`build`] module, or from the [`template`] of a rule file, in a
//! [`Draft`]. [`FileFix::new`] and
//! [`WorkspaceFix::new`] turn a draft into a fix that can be applied. They are the only way to
//! make one, and they refuse
//!
//! - edits that write over each other,
//! - code that is deleted without a [`Consent`], also when the caller allows unsafe fixes,
//! - edits that cross from one notebook cell into the next.
//!
//! A fixer that cannot decide alone returns a [`FixPlan`](plan::FixPlan), which asks. [`Batch`]
//! picks the fixes that fit together, [`converge`] applies batches until nothing is left,
//! [`Verifier`] checks the result, and [`Transaction`] writes it to disk.

pub mod build;
pub mod edit;
pub mod plan;
pub mod rewrite;
pub mod scope;
pub mod template;

mod batch;
mod converge;
mod deletion;
mod fix;
mod imports;
mod source;
mod transaction;
mod verify;
mod workspace;

pub use batch::Batch;
pub use converge::{MAX_FIX_PASSES, Settled, converge};
pub use deletion::{Consent, Deleted, SafeDeletion};
pub use fix::{Draft, FileFix, FixError, Layer};
pub use imports::Imports;
pub use ruff_diagnostics::{Edit, IsolationLevel};
pub use source::FileSource;
pub use transaction::{FileWrite, Recovered, Transaction};
pub use verify::{Finding, Recheck, Rejection, Verifier};
pub use workspace::{Change, FileChange, Remedy, WorkspaceFix};
