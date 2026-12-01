# Coalesce language server diagnostics and bound message reads

Status. Accepted.

The language server drains messages that have arrived before it handles the next queued message. A queued cancellation can remove a request before the server starts it. Each edit invalidates cached diagnostics and marks the document for publication, so several queued edits can use one lint of the latest text. The server publishes a pending result after at most 16 handled messages to keep a stream of client traffic from delaying publication indefinitely. Requests that need diagnostics can compute them before publication.

The standard input reader stops on the client's `exit` notification or end of stream. It validates `Content-Length` and grows the body buffer only as bytes arrive. An incomplete message therefore consumes space for the data sent, up to the configured message limit.

Consequences. Closing a document clears its pushed diagnostics because they describe the editor's copy. Package diagnostics are published only on a real file. An editor cannot display them at the virtual environment directory used by the CLI when the project has no `pyproject.toml`. Windows drive paths such as `C:\a.py` round-trip as `file:///C:/a.py`, while a UNC share uses the server as the URI authority.

Evidence. See `src/lsp.rs`, `src/lsp/transport.rs` and `src/lsp/uri.rs`.
