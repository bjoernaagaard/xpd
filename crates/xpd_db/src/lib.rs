//! Files, search paths and environment discovery behind the xpd query database.
//!
//! This crate is layer 2. It and `xpd_python` are the only crates that may depend on `ty_*`,
//! which `deny.toml` enforces, because those crates change their API in patch releases.

mod environment;
mod overlay;
mod project;

pub use environment::{Environment, discover_environment};
pub use overlay::OverlaySystem;
pub use project::{Db, ProjectInput};
