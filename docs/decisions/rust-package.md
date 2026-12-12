# Keep the Cargo package focused on build inputs

Status. Accepted.

The Cargo package and executable both use the name `xpd`, which lets `uvx xpd@latest` launch the command. The source archive includes build inputs, the README and rule reference text. The sample projects and developer tool configuration stay out of the archive.

The language server uses `lsp-server` for synchronous message channels and `lsp-types` for protocol values. Its own input and output threads handle standard I/O, so this path needs no asynchronous runtime.

Consequences. Clippy groups set defaults at lower priority than individual lints. Errors use `Result`; deliberate invariant failures can use `expect` with a reason. Lint annotations should explain the exception and expire when it stops applying.

Evidence. See `Cargo.toml`, `pyproject.toml` and `src/lsp/transport.rs`.
