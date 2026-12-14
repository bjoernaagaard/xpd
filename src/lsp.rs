//! `xpd lsp`: a language server for editors, over stdin and stdout. It lints the text the
//! editor holds with the code that `xpd check` runs, so both report the same issues.

mod project;
mod text;
mod transport;
pub(crate) mod uri;

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use crate::severity::Severity;
use crate::source;
use anyhow::{Context, Result};
use lsp_server::{Connection, ErrorCode, Message, Notification, Request, RequestId, Response};
use lsp_types::notification::{
    Cancel, DidChangeConfiguration, DidChangeTextDocument, DidChangeWatchedFiles,
    DidChangeWorkspaceFolders, DidCloseTextDocument, DidOpenTextDocument, DidSaveTextDocument,
    Exit, Notification as _, PublishDiagnostics, ShowMessage,
};
use lsp_types::request::{
    CodeActionRequest, DocumentDiagnosticRequest, HoverRequest, RegisterCapability, Request as _,
    Shutdown, WorkspaceDiagnosticRefresh,
};
use lsp_types::{
    CancelParams, CodeAction, CodeActionKind, CodeActionOptions, CodeActionOrCommand,
    CodeActionParams, CodeActionProviderCapability, CodeDescription, Diagnostic, DiagnosticOptions,
    DiagnosticServerCapabilities, DiagnosticSeverity, DidChangeConfigurationParams,
    DidChangeTextDocumentParams, DidChangeWatchedFilesParams,
    DidChangeWatchedFilesRegistrationOptions, DidChangeWorkspaceFoldersParams,
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
    DocumentChanges, DocumentDiagnosticParams, DocumentDiagnosticReport, FileSystemWatcher,
    FullDocumentDiagnosticReport, GlobPattern, Hover, HoverContents, HoverParams,
    HoverProviderCapability, InitializeParams, InitializeResult, MarkupContent, MarkupKind,
    MessageType, NumberOrString, OneOf, OptionalVersionedTextDocumentIdentifier,
    PublishDiagnosticsParams, Registration, RegistrationParams,
    RelatedFullDocumentDiagnosticReport, SaveOptions, ServerCapabilities, ServerInfo,
    ShowMessageParams, TextDocumentEdit, TextDocumentSyncCapability, TextDocumentSyncKind,
    TextDocumentSyncOptions, TextEdit, Uri, WatchKind, WorkspaceEdit,
    WorkspaceFoldersServerCapabilities, WorkspaceServerCapabilities,
};
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use self::project::{OpenProjects, Place};
use self::text::{Encoding, Lines};
use crate::catalog::{Catalog, HelpLink};
use crate::fix_safety::Applicability;
use crate::package_check::Calls;
use crate::report::Issue;
use crate::scan::{self, Found, Replacement};
use crate::workspace::Workspace;

/// The name on every diagnostic, and the last part of the fix-all kind.
const SOURCE: &str = "xpd";
/// The kind of the action that applies every fix, which an editor can run on save.
const FIX_ALL: CodeActionKind = CodeActionKind::new("source.fixAll.xpd");
/// Maximum incoming messages handled before giving pending diagnostics a turn.
const MAX_MESSAGES_BEFORE_PUBLISH: usize = 16;

/// Serves one client until it sends `exit`. The exit code is 0 when the client asked for
/// `shutdown` first and 1 otherwise, as the protocol says.
pub(crate) fn run() -> ExitCode {
    let (connection, io_threads) = match transport::connect() {
        Ok(connected) => connected,
        Err(e) => {
            eprintln!("xpd lsp: {e}");
            return ExitCode::FAILURE;
        }
    };
    let code = match serve(&connection) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("xpd lsp: {e:#}");
            return ExitCode::FAILURE;
        }
    };
    drop(connection);
    if let Err(e) = io_threads.join() {
        eprintln!("xpd lsp: {e}");
        return ExitCode::FAILURE;
    }
    code
}

/// Answers `initialize` and serves the client until it exits.
///
/// The client's diagnostic refresh support is read from the raw request at
/// `capabilities.workspace.diagnostics.refreshSupport`, because lsp-types 0.97.0 parses only
/// the singular `diagnostic` field and would drop the plural one that clients send.
fn serve(connection: &Connection) -> Result<ExitCode> {
    let (id, params) = connection
        .initialize_start()
        .context("the client sent no initialize request")?;
    let refresh = params
        .pointer("/capabilities/workspace/diagnostics/refreshSupport")
        .and_then(Value::as_bool);
    let params: InitializeParams =
        serde_json::from_value(params).context("the initialize request has invalid params")?;
    let refresh = refresh.or_else(|| {
        params
            .capabilities
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.diagnostic.as_ref())
            .and_then(|diagnostic| diagnostic.refresh_support)
    });
    let refresh = if refresh == Some(true) {
        Refresh::Supported
    } else {
        Refresh::Unsupported
    };
    let mut server = Server::new(connection, &params, refresh);
    let watches = params
        .capabilities
        .workspace
        .as_ref()
        .and_then(|workspace| workspace.did_change_watched_files.as_ref())
        .is_some_and(|watcher| watcher.dynamic_registration == Some(true));
    let options = params.initialization_options.unwrap_or_default();
    let invalid_options = server.settings.update(&options).err();
    let result = InitializeResult {
        capabilities: server.capabilities(),
        server_info: Some(ServerInfo {
            name: SOURCE.to_owned(),
            version: Some(env!("CARGO_PKG_VERSION").to_owned()),
        }),
    };
    connection
        .initialize_finish(id, serde_json::to_value(result)?)
        .context("the client did not confirm the initialize result")?;
    if watches {
        let rule_files = DidChangeWatchedFilesRegistrationOptions {
            watchers: vec![FileSystemWatcher {
                glob_pattern: GlobPattern::String("**/*.{yml,yaml}".to_owned()),
                kind: Some(WatchKind::all()),
            }],
        };
        let params = RegistrationParams {
            registrations: vec![Registration {
                id: "xpd-rule-watchers".to_owned(),
                method: DidChangeWatchedFiles::METHOD.to_owned(),
                register_options: Some(serde_json::to_value(rule_files)?),
            }],
        };
        server.send(
            Request::new(
                RequestId::from("xpd-rule-watchers".to_owned()),
                RegisterCapability::METHOD.to_owned(),
                params,
            )
            .into(),
        );
    }
    if let Some(e) = invalid_options {
        server.show(MessageType::WARNING, format!("xpd: {e:#}"));
    }
    let mut waiting = VecDeque::new();
    let mut handled_since_publish = 0usize;
    loop {
        for message in connection.receiver.try_iter() {
            server.queue(&mut waiting, message);
        }
        if handled_since_publish >= MAX_MESSAGES_BEFORE_PUBLISH && server.publish_next() {
            handled_since_publish = 0;
            continue;
        }
        let Some(message) = waiting.pop_front() else {
            if server.publish_next() {
                handled_since_publish = 0;
                continue;
            }
            match connection.receiver.recv() {
                Ok(message) => server.queue(&mut waiting, message),
                Err(_) => return Ok(ExitCode::FAILURE),
            }
            continue;
        };
        handled_since_publish += 1;
        match message {
            Message::Request(request) if request.method == Shutdown::METHOD => {
                server.send(Response::new_ok(request.id, ()).into());
                return Ok(wait_for_exit(connection, waiting));
            }
            Message::Request(request) => server.request(request),
            Message::Notification(notification) if notification.method == Exit::METHOD => {
                return Ok(ExitCode::FAILURE);
            }
            Message::Notification(notification) => server.notification(notification),
            Message::Response(_) => {}
        }
    }
}

/// After `shutdown`, the server only waits for `exit` and refuses every request.
fn wait_for_exit(connection: &Connection, waiting: VecDeque<Message>) -> ExitCode {
    for message in waiting.into_iter().chain(&connection.receiver) {
        match message {
            Message::Notification(notification) if notification.method == Exit::METHOD => {
                return ExitCode::SUCCESS;
            }
            Message::Request(request) => {
                let refusal = failure(ErrorCode::InvalidRequest, "the server is shut down");
                let response = Response {
                    id: request.id,
                    response_result: Err(refusal),
                };
                let _ = connection.sender.send(response.into());
            }
            Message::Notification(_) | Message::Response(_) => {}
        }
    }
    ExitCode::FAILURE
}

fn failure(code: ErrorCode, message: impl Into<String>) -> lsp_server::ResponseError {
    #[expect(
        clippy::as_conversions,
        reason = "ErrorCode is a C-like enum of the protocol's i32 codes, without a From impl"
    )]
    let code = code as i32;
    lsp_server::ResponseError {
        code,
        message: message.into(),
        data: None,
    }
}

/// The options of `xpd check` that mean something in an editor.
#[derive(Debug, Default)]
struct Settings {
    /// `--unsafe-fixes`: the fix-all action also applies the fixes that may change behavior.
    unsafe_fixes: bool,
}

/// The settings a client sent. A key it leaves out keeps its value.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsUpdate {
    unsafe_fixes: Option<bool>,
}

impl Settings {
    /// Reads `initializationOptions` or the settings of `workspace/didChangeConfiguration`.
    /// A client may send xpd's settings alone or under the key `xpd`.
    fn update(&mut self, sent: &Value) -> Result<()> {
        let sent = sent.get(SOURCE).unwrap_or(sent);
        if sent.is_null() {
            return Ok(());
        }
        let update: SettingsUpdate = serde_json::from_value(sent.clone())
            .context("invalid settings. xpd reads {\"unsafeFixes\": true or false}")?;
        if let Some(unsafe_fixes) = update.unsafe_fixes {
            self.unsafe_fixes = unsafe_fixes;
        }
        Ok(())
    }

    /// The fix level of the fix-all action, as `--fix` and `--fix --unsafe-fixes` pick it.
    fn allowed(&self) -> Applicability {
        if self.unsafe_fixes {
            Applicability::Unsafe
        } else {
            Applicability::Safe
        }
    }
}

/// How the client wants its diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Delivery {
    /// The server sends `textDocument/publishDiagnostics` after every change.
    Push,
    /// The client asks with `textDocument/diagnostic`. Pushing as well would show every issue
    /// twice.
    Pull(Refresh),
}

/// Whether the client answers `workspace/diagnostic/refresh`, which asks it to pull again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refresh {
    Supported,
    Unsupported,
}

/// How an edit names the document it changes.
#[derive(Debug, Clone, Copy)]
enum EditForm {
    /// `documentChanges`, which carries the document's version, so the client refuses an edit
    /// that was made for older text.
    Versioned,
    /// `changes`, which every client reads.
    Plain,
}

/// What the client said it can do, for the parts where the server has a choice.
#[derive(Debug, Clone, Copy)]
struct Client {
    encoding: Encoding,
    delivery: Delivery,
    edit_form: EditForm,
    hover_format: HoverFormat,
}

/// The format of a hover. A rule's documentation is Markdown, and a client that cannot draw
/// Markdown gets the same text as it is.
#[derive(Debug, Clone, Copy)]
enum HoverFormat {
    Markdown,
    PlainText,
}

impl Client {
    fn new(params: &InitializeParams, refresh: Refresh) -> Self {
        let capabilities = &params.capabilities;
        let general = capabilities.general.as_ref();
        let text_document = capabilities.text_document.as_ref();
        let workspace = capabilities.workspace.as_ref();
        let encodings = general.and_then(|general| general.position_encodings.as_deref());
        let pulls = text_document.is_some_and(|document| document.diagnostic.is_some());
        let versioned = workspace
            .and_then(|workspace| workspace.workspace_edit.as_ref())
            .and_then(|edit| edit.document_changes)
            .unwrap_or(false);
        let markdown = text_document
            .and_then(|document| document.hover.as_ref())
            .and_then(|hover| hover.content_format.as_ref())
            .is_some_and(|formats| formats.contains(&MarkupKind::Markdown));
        Self {
            encoding: Encoding::negotiate(encodings),
            delivery: if pulls {
                Delivery::Pull(refresh)
            } else {
                Delivery::Push
            },
            edit_form: if versioned {
                EditForm::Versioned
            } else {
                EditForm::Plain
            },
            hover_format: if markdown {
                HoverFormat::Markdown
            } else {
                HoverFormat::PlainText
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Reload {
    Rules,
    WithImports,
}

/// One open document: the text the editor holds, which may differ from the file on disk.
#[derive(Debug)]
struct Document {
    uri: Uri,
    /// `None` for a document the server read from disk because the client never opened it.
    version: Option<i32>,
    text: String,
    place: Place,
    /// The issues of `text` at `place`, once something asked for them. `None` after the text,
    /// the place or the project's rules changed.
    linted: Option<Linted>,
}

/// A document's issues, with the rules that found them.
#[derive(Debug)]
struct Linted {
    workspace: Arc<Workspace>,
    analysis: scan::Linted,
}

/// The issues of `document`, linted now unless the document still holds them. Diagnostics, a
/// hover and a code action for one version of a document share one lint this way.
fn lint<'d>(
    workspace: &mut OpenProjects,
    document: &'d mut Document,
) -> Result<(&'d Document, &'d Linted)> {
    if document.linted.is_none() {
        let project = workspace.get_or_load_project(&document.place.root)?;
        let workspace = Arc::clone(&project.workspace);
        let disk = document.place.disk();
        let file = source::File {
            path: &document.place.path,
            disk: Some(&disk),
        };
        let mut analysis = workspace.analyze(file, &document.text);
        if disk
            .extension()
            .is_some_and(|ext| ext == "yml" || ext == "yaml")
        {
            let error = workspace
                .catalog
                .validate_document(&disk, &document.text)
                .err()
                .map(|error| format!("{error:#}"))
                .or_else(|| project.error.clone());
            if let Some(message) = error {
                analysis.found.push(Found::invalid_rule(
                    document.place.path.clone(),
                    &document.text,
                    message,
                ));
            }
        }
        document.linted = Some(Linted {
            workspace,
            analysis,
        });
    }
    let document: &'d Document = document;
    let linted = document
        .linted
        .as_ref()
        .context("the document was not linted")?;
    Ok((document, linted))
}

/// The part of a match that the editor marks: from where the match starts, which is the
/// position `xpd check` prints, to where it ends or its first line ends. Marking a whole loop
/// for an issue about its first line would hide the other issues inside it.
fn marked(found: &Found, lines: &Lines<'_>) -> Range<usize> {
    let start = found.range.start;
    start..found.range.end.min(lines.line_end(start))
}

fn lsp_range(lines: &Lines<'_>, bytes: &Range<usize>) -> lsp_types::Range {
    lsp_types::Range {
        start: lines.position(bytes.start),
        end: lines.position(bytes.end),
    }
}

fn severity(severity: Severity) -> DiagnosticSeverity {
    match severity {
        Severity::Error => DiagnosticSeverity::ERROR,
        Severity::Warning => DiagnosticSeverity::WARNING,
        Severity::Info => DiagnosticSeverity::INFORMATION,
        Severity::Hint | Severity::Off => DiagnosticSeverity::HINT,
    }
}

/// The diagnostic for `issue` at `range`: its rule as the code, with `url`, the page about the
/// rule, as the code's link.
fn diagnostic(issue: &Issue, range: lsp_types::Range, url: Option<&str>) -> Diagnostic {
    Diagnostic {
        range,
        severity: Some(severity(issue.severity)),
        code: Some(NumberOrString::String(issue.id.name().to_owned())),
        code_description: url
            .and_then(|href| href.parse().ok())
            .map(|href| CodeDescription { href }),
        source: Some(SOURCE.to_owned()),
        message: issue.message.clone(),
        ..Diagnostic::default()
    }
}

/// The diagnostic for `found`. A rule of xpd links to its published page, and a
/// project's own rule links to the page it names, or to its file.
fn found_diagnostic(catalog: &Catalog, found: &Found, range: lsp_types::Range) -> Diagnostic {
    let url = rule_help(catalog, found).and_then(|(_, url)| url);
    diagnostic(&found.issue(), range, url.as_deref())
}

fn diagnostics(document: &Document, linted: &Linted, encoding: Encoding) -> Vec<Diagnostic> {
    let lines = Lines::new(&document.text, encoding);
    linted
        .analysis
        .found
        .iter()
        .map(|found| {
            found_diagnostic(
                &linted.workspace.catalog,
                found,
                lsp_range(&lines, &marked(found, &lines)),
            )
        })
        .collect()
}

fn rule_help<'a>(catalog: &'a Catalog, found: &Found) -> Option<(&'a str, Option<String>)> {
    let (doc, link) = catalog.help(found.id())?;
    let url = match link {
        Some(HelpLink::Url(url)) => Some(url),
        Some(HelpLink::File(path)) => uri::from_path(&path).map(|uri| uri.as_str().to_owned()),
        None => None,
    };
    Some((doc, url))
}

/// The range of `old` that differs from `new`, with the text `new` has there. The fix-all
/// action sends this and not the whole document, so the editor keeps its cursor and folds.
fn changed_part(old: &str, new: &str) -> Replacement {
    let same = |(a, b): &(u8, u8)| a == b;
    let prefix = old.bytes().zip(new.bytes()).take_while(same).count();
    let prefix = old.floor_char_boundary(prefix);
    let (old_rest, new_rest) = (&old[prefix..], &new[prefix..]);
    let suffix = old_rest
        .bytes()
        .rev()
        .zip(new_rest.bytes().rev())
        .take_while(same)
        .count();
    let old_end = old.ceil_char_boundary(old.len() - suffix);
    let new_end = new.len() - (old.len() - old_end);
    Replacement {
        range: prefix..old_end,
        text: new[prefix..new_end].to_owned(),
    }
}

/// Whether a client that asks for the kinds in `only` wants an action of `kind`. A kind
/// includes the kinds below it, so `source.fixAll` asks for `source.fixAll.xpd` too.
fn wants(only: Option<&[CodeActionKind]>, kind: &CodeActionKind) -> bool {
    only.is_none_or(|only| {
        only.iter().any(|asked| {
            kind.as_str()
                .strip_prefix(asked.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        })
    })
}

struct Server<'c> {
    connection: &'c Connection,
    client: Client,
    settings: Settings,
    workspace: OpenProjects,
    /// The open documents, by their address as the client wrote it.
    documents: HashMap<String, Document>,
    /// The file that holds each project's package warnings, by the project's folder.
    package_files: HashMap<PathBuf, Uri>,
    /// Workspace-level diagnostics per project root, keyed by canonical file path.
    structural_hints: HashMap<PathBuf, HashMap<PathBuf, Vec<Issue>>>,
    /// Last time workspace-level structural hints were computed per project root.
    structural_hints_at: HashMap<PathBuf, std::time::Instant>,
    /// The open documents whose issues the client does not have yet, when the server pushes
    /// them.
    unpublished: BTreeSet<String>,
    /// Project roots whose package diagnostics need to be recomputed and published.
    pending_packages: BTreeSet<PathBuf>,
    /// The number of requests the server has sent, which makes the next request's id.
    sent_requests: i32,
}

impl<'c> Server<'c> {
    fn new(connection: &'c Connection, params: &InitializeParams, refresh: Refresh) -> Self {
        let mut workspace = OpenProjects::default();
        #[expect(
            deprecated,
            reason = "a client older than workspace folders names its one folder in rootUri"
        )]
        let root = params.root_uri.as_ref();
        match &params.workspace_folders {
            Some(folders) => folders
                .iter()
                .for_each(|folder| workspace.add_folder(&folder.uri)),
            None => root.into_iter().for_each(|root| workspace.add_folder(root)),
        }
        Self {
            connection,
            client: Client::new(params, refresh),
            settings: Settings::default(),
            workspace,
            documents: HashMap::new(),
            package_files: HashMap::new(),
            structural_hints: HashMap::new(),
            structural_hints_at: HashMap::new(),
            unpublished: BTreeSet::new(),
            pending_packages: BTreeSet::new(),
            sent_requests: 0,
        }
    }

    /// Only what the server answers. xpd has no data for completion, definitions, symbols,
    /// formatting or anything else that is missing here.
    fn capabilities(&self) -> ServerCapabilities {
        ServerCapabilities {
            position_encoding: Some(self.client.encoding.kind()),
            text_document_sync: Some(TextDocumentSyncCapability::Options(
                TextDocumentSyncOptions {
                    open_close: Some(true),
                    change: Some(TextDocumentSyncKind::INCREMENTAL),
                    save: Some(
                        SaveOptions {
                            include_text: Some(false),
                        }
                        .into(),
                    ),
                    ..TextDocumentSyncOptions::default()
                },
            )),
            hover_provider: Some(HoverProviderCapability::Simple(true)),
            code_action_provider: Some(CodeActionProviderCapability::Options(CodeActionOptions {
                code_action_kinds: Some(vec![CodeActionKind::QUICKFIX, FIX_ALL]),
                ..CodeActionOptions::default()
            })),
            diagnostic_provider: Some(DiagnosticServerCapabilities::Options(DiagnosticOptions {
                identifier: Some(SOURCE.to_owned()),
                inter_file_dependencies: false,
                workspace_diagnostics: false,
                ..DiagnosticOptions::default()
            })),
            workspace: Some(WorkspaceServerCapabilities {
                workspace_folders: Some(WorkspaceFoldersServerCapabilities {
                    supported: Some(true),
                    change_notifications: Some(OneOf::Left(true)),
                }),
                file_operations: None,
            }),
            ..ServerCapabilities::default()
        }
    }

    /// A failed send means the client is gone, and then the loop that reads its messages ends.
    fn send(&self, message: Message) {
        let _ = self.connection.sender.send(message);
    }

    fn notify<N: lsp_types::notification::Notification>(&self, params: N::Params) {
        self.send(Notification::new(N::METHOD.to_owned(), params).into());
    }

    fn show(&self, typ: MessageType, message: String) {
        self.notify::<ShowMessage>(ShowMessageParams { typ, message });
    }

    /// Puts a message of the client behind the ones that wait in `waiting`. A
    /// `$/cancelRequest` takes the request it names out of them and answers it as cancelled.
    /// It does nothing for a request the server has answered, as the protocol allows.
    fn queue(&self, waiting: &mut VecDeque<Message>, message: Message) {
        let cancelled = match &message {
            Message::Notification(notification) if notification.method == Cancel::METHOD => {
                serde_json::from_value::<CancelParams>(notification.params.clone()).ok()
            }
            _ => {
                waiting.push_back(message);
                return;
            }
        };
        let Some(cancelled) = cancelled else {
            return;
        };
        let id = match cancelled.id {
            NumberOrString::Number(id) => RequestId::from(id),
            NumberOrString::String(id) => RequestId::from(id),
        };
        let named = waiting.iter().position(
            |waits| matches!(waits, Message::Request(request) if request.id == id && request.method != Shutdown::METHOD),
        );
        if let Some(Message::Request(request)) = named.and_then(|at| waiting.remove(at)) {
            let response = Response {
                id: request.id,
                response_result: Err(failure(
                    ErrorCode::RequestCanceled,
                    format!("the client cancelled {}", request.method),
                )),
            };
            self.send(response.into());
        }
    }

    /// Sends the issues of one pending document or project root, and returns whether any waited.
    fn publish_next(&mut self) -> bool {
        if let Some(key) = self.unpublished.pop_first() {
            if let Err(e) = self.publish(&key) {
                self.show(MessageType::ERROR, format!("xpd: {e:#}"));
            }
            return true;
        }
        while let Some(root) = self.pending_packages.pop_first() {
            if !self.roots().contains(&root) {
                continue;
            }
            if let Err(e) = self.publish_package_issues(&root) {
                self.show(MessageType::ERROR, format!("xpd: {e:#}"));
            }
            return true;
        }
        false
    }

    fn request(&mut self, request: Request) {
        let Request { id, method, params } = request;
        let answer = match method.as_str() {
            HoverRequest::METHOD => self.answer(params, Self::hover),
            CodeActionRequest::METHOD => self.answer(params, Self::code_actions),
            DocumentDiagnosticRequest::METHOD => self.answer(params, Self::pull_diagnostics),
            _ => Err(failure(
                ErrorCode::MethodNotFound,
                format!("xpd does not answer {method}"),
            )),
        };
        let response = Response {
            id,
            response_result: answer,
        };
        self.send(response.into());
    }

    fn answer<P: DeserializeOwned, R: Serialize>(
        &mut self,
        params: Value,
        handler: fn(&mut Self, P) -> Result<R>,
    ) -> Result<Value, lsp_server::ResponseError> {
        let params = serde_json::from_value(params)
            .map_err(|e| failure(ErrorCode::InvalidParams, e.to_string()))?;
        handler(self, params)
            .and_then(|result| Ok(serde_json::to_value(result)?))
            .map_err(|e| failure(ErrorCode::InternalError, format!("{e:#}")))
    }

    fn notification(&mut self, notification: Notification) {
        let Notification { method, params } = notification;
        let handled = match method.as_str() {
            DidOpenTextDocument::METHOD => self.handle(params, Self::did_open),
            DidChangeTextDocument::METHOD => self.handle(params, Self::did_change),
            DidSaveTextDocument::METHOD => self.handle(params, Self::did_save),
            DidCloseTextDocument::METHOD => self.handle_infallible(params, Self::did_close),
            DidChangeConfiguration::METHOD => self.handle(params, Self::did_change_configuration),
            DidChangeWatchedFiles::METHOD => self.handle(params, Self::did_change_watched_files),
            DidChangeWorkspaceFolders::METHOD => {
                self.handle(params, Self::did_change_workspace_folders)
            }
            _ => Ok(()),
        };
        if let Err(e) = handled {
            self.show(MessageType::ERROR, format!("xpd: {method}: {e:#}"));
        }
    }

    fn handle<P: DeserializeOwned>(
        &mut self,
        params: Value,
        handler: fn(&mut Self, P) -> Result<()>,
    ) -> Result<()> {
        handler(self, serde_json::from_value(params)?)
    }

    fn handle_infallible<P: DeserializeOwned>(
        &mut self,
        params: Value,
        handler: fn(&mut Self, P),
    ) -> Result<()> {
        handler(self, serde_json::from_value(params)?);
        Ok(())
    }

    fn did_open(&mut self, params: DidOpenTextDocumentParams) -> Result<()> {
        let opened = params.text_document;
        let place = self.workspace.place(&opened.uri);
        let root = place.root.clone();
        let document = Document {
            uri: opened.uri,
            version: Some(opened.version),
            text: opened.text,
            place,
            linted: None,
        };
        let key = document.uri.as_str().to_owned();
        self.documents.insert(key.clone(), document);
        if self.client.delivery == Delivery::Push {
            self.unpublished.insert(key);
        }
        self.refresh_project(&root, Reload::Rules)
    }

    fn did_change(&mut self, params: DidChangeTextDocumentParams) -> Result<()> {
        let key = params.text_document.uri.as_str();
        let document = self
            .documents
            .get_mut(key)
            .with_context(|| format!("{key} is not open"))?;
        for change in params.content_changes {
            text::apply(&mut document.text, change, self.client.encoding);
        }
        document.version = Some(params.text_document.version);
        document.linted = None;
        if self.client.delivery == Delivery::Push {
            self.unpublished.insert(key.to_owned());
        }
        Ok(())
    }

    /// A save is when the project may have changed too, for example after `uv add`, so the
    /// server reads the venv again. The saved file can also be a module that another open
    /// document imports, which a rule reads from disk, so the documents of the project are
    /// linted again.
    fn did_save(&mut self, params: DidSaveTextDocumentParams) -> Result<()> {
        let uri = params.text_document.uri;
        let Some(document) = self.documents.get(uri.as_str()) else {
            return Ok(());
        };
        let root = document.place.root.clone();
        self.refresh_project(&root, Reload::WithImports)
    }

    fn did_close(&mut self, params: DidCloseTextDocumentParams) {
        let uri = params.text_document.uri;
        let Some(closed) = self.documents.remove(uri.as_str()) else {
            return;
        };
        self.unpublished.remove(uri.as_str());
        if self.client.delivery == Delivery::Push {
            self.notify::<PublishDiagnostics>(PublishDiagnosticsParams::new(uri, Vec::new(), None));
        }
        let root = closed.place.root;
        if self.roots().contains(&root) {
            self.pending_packages.insert(root);
        } else {
            self.close_project(&root);
        }
    }

    fn did_change_configuration(&mut self, params: DidChangeConfigurationParams) -> Result<()> {
        let settings = params.settings;
        self.settings.update(&settings)
    }

    fn did_change_watched_files(&mut self, params: DidChangeWatchedFilesParams) -> Result<()> {
        let changed = params.changes.into_iter().any(|change| {
            uri::to_path(&change.uri).is_some_and(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "yml" || extension == "yaml")
            })
        });
        if !changed {
            return Ok(());
        }
        for root in self.roots() {
            self.refresh_project(&root, Reload::Rules)?;
        }
        Ok(())
    }

    /// A document may now belong to another project, with another venv and another path for
    /// the globs of the rules, so every document is placed and linted again.
    fn did_change_workspace_folders(
        &mut self,
        params: DidChangeWorkspaceFoldersParams,
    ) -> Result<()> {
        let event = params.event;
        for folder in event.removed {
            self.workspace.remove_folder(&folder.uri);
        }
        for folder in event.added {
            self.workspace.add_folder(&folder.uri);
        }
        let before = self.roots();
        for (key, document) in &mut self.documents {
            document.place = self.workspace.place(&document.uri);
            document.linted = None;
            if self.client.delivery == Delivery::Push {
                self.unpublished.insert(key.clone());
            }
        }
        let now = self.roots();
        for root in before.difference(&now) {
            self.close_project(root);
        }
        for root in &now {
            self.workspace.refresh(root)?;
            self.pending_packages.insert(root.clone());
        }
        if self.client.delivery == Delivery::Pull(Refresh::Supported) {
            self.ask_to_pull_again();
        }
        Ok(())
    }

    /// The project folders of the open documents.
    fn roots(&self) -> BTreeSet<PathBuf> {
        self.documents
            .values()
            .map(|document| document.place.root.clone())
            .collect()
    }

    /// Minimum interval between workspace-wide structural hint rescans for one project root.
    const STRUCTURAL_HINTS_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(2);

    /// Reads the venv of the project in `root` again, and brings what the client shows for the
    /// project up to date.
    fn refresh_project(&mut self, root: &Path, reload: Reload) -> Result<()> {
        let refreshed = self.workspace.refresh(root)?;
        let now = std::time::Instant::now();
        let cooled_down = self
            .structural_hints_at
            .get(root)
            .is_none_or(|last| now.duration_since(*last) >= Self::STRUCTURAL_HINTS_COOLDOWN);
        let should_scan_hints = !self.structural_hints.contains_key(root)
            || ((refreshed || matches!(reload, Reload::WithImports)) && cooled_down);
        if should_scan_hints {
            let hints = self
                .workspace
                .get_or_load_project(root)
                .map_or_default(|loaded| {
                    crate::workspace_rules::lsp_workspace_issues(root, &loaded.workspace.catalog)
                });
            self.structural_hints.insert(root.to_path_buf(), hints);
            self.structural_hints_at.insert(root.to_path_buf(), now);
        }
        if refreshed || matches!(reload, Reload::WithImports) {
            self.lint_again(root);
        }
        self.pending_packages.insert(root.to_path_buf());
        Ok(())
    }

    /// Drops the issues of every open document of the project in `root`, and has the client
    /// show the new ones.
    fn lint_again(&mut self, root: &Path) {
        let documents = self.documents.iter_mut();
        for (key, document) in documents.filter(|(_, document)| document.place.root == root) {
            document.linted = None;
            if self.client.delivery == Delivery::Push {
                self.unpublished.insert(key.clone());
            }
        }
        if self.client.delivery == Delivery::Pull(Refresh::Supported) {
            self.ask_to_pull_again();
        }
    }

    /// Takes back the package warnings of the project in `root`, after its last document
    /// closed or moved to another project.
    fn close_project(&mut self, root: &Path) {
        self.pending_packages.remove(root);
        self.structural_hints.remove(root);
        self.structural_hints_at.remove(root);
        if let Some(file) = self.package_files.remove(root) {
            self.notify::<PublishDiagnostics>(PublishDiagnosticsParams::new(
                file,
                Vec::new(),
                None,
            ));
        }
        self.workspace.forget(root);
    }

    fn ask_to_pull_again(&mut self) {
        self.sent_requests += 1;
        let id = RequestId::from(self.sent_requests);
        let method = WorkspaceDiagnosticRefresh::METHOD.to_owned();
        self.send(Request::new(id, method, ()).into());
    }

    /// Sends the issues of the open document `key`.
    fn publish(&mut self, key: &str) -> Result<()> {
        let document = self
            .documents
            .get_mut(key)
            .context("the document is not open")?;
        let root = document.place.root.clone();
        let file_path = uri::to_path(&document.uri)
            .and_then(|path| std::fs::canonicalize(&path).ok().or(Some(path)));
        let (document, linted) = lint(&mut self.workspace, document)?;
        let mut items = diagnostics(document, linted, self.client.encoding);
        append_structural_hints(
            &self.structural_hints,
            &root,
            file_path.as_deref(),
            &mut items,
        );
        let params = PublishDiagnosticsParams::new(document.uri.clone(), items, document.version);
        self.notify::<PublishDiagnostics>(params);
        Ok(())
    }

    /// Sends the warnings about packages that the venv of the project in `root` lacks. They
    /// are about the project and not about a document, so they go on the first line of the
    /// project's `pyproject.toml`, which is the file `xpd check` names for them. The client
    /// never asks for that file, so they are pushed to every client. A check with `onlyWhere`
    /// looks at the project's open documents, which the server holds, and not at other files.
    fn publish_package_issues(&mut self, root: &Path) -> Result<()> {
        let mut calls = Calls::default();
        let documents = self.documents.values_mut();
        for document in documents.filter(|document| document.place.root == root) {
            let (_, linted) = lint(&mut self.workspace, document)?;
            calls.merge(linted.analysis.calls.clone());
        }
        let issues = self
            .workspace
            .get_or_load_project(root)?
            .workspace
            .package_issues(&calls)?;
        let file = issues
            .first()
            .map(|issue| root.join(&issue.file))
            .filter(|file| file.is_file())
            .and_then(|file| uri::from_path(&file));
        let top = lsp_types::Range::default();
        let diagnostics: Vec<Diagnostic> = file
            .iter()
            .flat_map(|_| {
                issues
                    .iter()
                    .map(|issue| diagnostic(issue, top, issue.help.as_deref()))
            })
            .collect();
        let before = match &file {
            Some(file) => self.package_files.insert(root.to_path_buf(), file.clone()),
            None => self.package_files.remove(root),
        };
        if let Some(before) = before.filter(|before| Some(before) != file.as_ref()) {
            self.notify::<PublishDiagnostics>(PublishDiagnosticsParams::new(
                before,
                Vec::new(),
                None,
            ));
        }
        if let Some(file) = file {
            self.notify::<PublishDiagnostics>(PublishDiagnosticsParams::new(
                file,
                diagnostics,
                None,
            ));
        }
        Ok(())
    }

    /// `textDocument/diagnostic`. A document the client has not opened is read from disk.
    fn pull_diagnostics(
        &mut self,
        params: DocumentDiagnosticParams,
    ) -> Result<DocumentDiagnosticReport> {
        let uri = params.text_document.uri;
        let mut on_disk;
        let document = if let Some(document) = self.documents.get_mut(uri.as_str()) {
            Some(document)
        } else {
            let text = uri::to_path(&uri)
                .map(|path| source::read_optional(&path))
                .transpose()?
                .flatten();
            on_disk = text.map(|text| Document {
                place: self.workspace.place(&uri),
                uri,
                version: None,
                text,
                linted: None,
            });
            on_disk.as_mut()
        };
        let items = match document {
            Some(document) => {
                let root = document.place.root.clone();
                let file_path = uri::to_path(&document.uri)
                    .and_then(|path| std::fs::canonicalize(&path).ok().or(Some(path)));
                let (document, linted) = lint(&mut self.workspace, document)?;
                let mut found = diagnostics(document, linted, self.client.encoding);
                if !self.structural_hints.contains_key(&root) {
                    let hints = crate::workspace_rules::lsp_workspace_issues(
                        &root,
                        &linted.workspace.catalog,
                    );
                    self.structural_hints.insert(root.clone(), hints);
                    self.structural_hints_at
                        .insert(root.clone(), std::time::Instant::now());
                }
                append_structural_hints(
                    &self.structural_hints,
                    &root,
                    file_path.as_deref(),
                    &mut found,
                );
                found
            }
            None => Vec::new(),
        };
        Ok(DocumentDiagnosticReport::Full(
            RelatedFullDocumentDiagnosticReport {
                related_documents: None,
                full_document_diagnostic_report: FullDocumentDiagnosticReport {
                    result_id: None,
                    items,
                },
            },
        ))
    }

    /// The documentation of the rules that report the place under the cursor.
    fn hover(&mut self, params: HoverParams) -> Result<Option<Hover>> {
        let at = params.text_document_position_params;
        let Some(document) = self.documents.get_mut(at.text_document.uri.as_str()) else {
            return Ok(None);
        };
        let (document, linted) = lint(&mut self.workspace, document)?;
        let lines = Lines::new(&document.text, self.client.encoding);
        let offset = lines.offset(at.position);
        let mut sections: Vec<String> = Vec::new();
        let mut range = None;
        for found in &linted.analysis.found {
            let marked = marked(found, &lines);
            if !(marked.contains(&offset) || marked == (offset..offset)) {
                continue;
            }
            let Some((doc, url)) = rule_help(&linted.workspace.catalog, found) else {
                continue;
            };
            let name = found.id().to_string();
            let link = url.map_or_else(|| name.clone(), |url| format!("[{name}]({url})"));
            let section = format!("{}\n\n{link}", doc.trim_end());
            if !sections.contains(&section) {
                sections.push(section);
            }
            range.get_or_insert_with(|| lsp_range(&lines, &marked));
        }
        if sections.is_empty() {
            return Ok(None);
        }
        Ok(Some(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: match self.client.hover_format {
                    HoverFormat::Markdown => MarkupKind::Markdown,
                    HoverFormat::PlainText => MarkupKind::PlainText,
                },
                value: sections.join("\n\n---\n\n"),
            }),
            range,
        }))
    }

    /// One quick fix for each fixable issue in the asked range, and one action that applies
    /// every fix of the document as `xpd check --fix` does.
    fn code_actions(&mut self, params: CodeActionParams) -> Result<Vec<CodeActionOrCommand>> {
        let CodeActionParams {
            text_document,
            range,
            context,
            ..
        } = params;
        let Some(document) = self.documents.get_mut(text_document.uri.as_str()) else {
            return Ok(Vec::new());
        };
        let only = context.only.as_deref();
        let form = self.client.edit_form;
        let (document, linted) = lint(&mut self.workspace, document)?;
        let lines = Lines::new(&document.text, self.client.encoding);
        let asked = lines.offset(range.start)..lines.offset(range.end);
        let mut actions = Vec::new();
        if wants(only, &CodeActionKind::QUICKFIX) {
            let disk = document.place.disk();
            let file = source::File {
                path: &document.place.path,
                disk: Some(&disk),
            };
            let plans_for_doc = collect_doc_plans(linted, file, &document.text);
            for found in &linted.analysis.found {
                let marked = marked(found, &lines);
                if marked.start > asked.end || asked.start > marked.end {
                    continue;
                }
                let name = found.id().to_string();
                if let Some(fix) = &found.fix {
                    let changes = fix.edits(&document.text);
                    actions.push(CodeAction {
                        title: match fix.level {
                            Applicability::Safe => format!("xpd: fix {name}"),
                            Applicability::Unsafe => {
                                format!("xpd: fix {name} (unsafe fix, may change behavior)")
                            }
                        },
                        kind: Some(CodeActionKind::QUICKFIX),
                        diagnostics: Some(vec![found_diagnostic(
                            &linted.workspace.catalog,
                            found,
                            lsp_range(&lines, &marked),
                        )]),
                        edit: Some(edit(form, document, &lines, &changes)),
                        is_preferred: Some(fix.level == Applicability::Safe),
                        ..CodeAction::default()
                    });
                } else if let Some(spec) = &found.fix_plan {
                    let ctx = QuickFixCtx {
                        form,
                        document,
                        linted,
                        lines: &lines,
                        file,
                        plans: plans_for_doc.as_deref(),
                    };
                    ctx.push_plan_quick_fixes(&mut actions, found, &marked, spec);
                }
            }
        }
        let allowed = self.settings.allowed();
        let fixable = |found: &Found| found.fix.as_ref().is_some_and(|fix| fix.level <= allowed);
        if wants(only, &FIX_ALL) && linted.analysis.found.iter().any(fixable) {
            let disk = document.place.disk();
            let file = source::File {
                path: &document.place.path,
                disk: Some(&disk),
            };
            let (fixed, count, hit_limit) =
                match linted.workspace.fix(file, document.text.clone(), allowed) {
                    scan::Fixed::Converged { source, count } => (source, count, false),
                    scan::Fixed::PassLimit { source, count } => (source, count, true),
                };
            if count > 0 {
                let change = changed_part(&document.text, &fixed);
                let base_title = match allowed {
                    Applicability::Safe => "xpd: apply every safe fix",
                    Applicability::Unsafe => {
                        "xpd: apply every fix, also unsafe ones that may change behavior"
                    }
                };
                let title = if hit_limit {
                    format!("{base_title} (stopped at pass limit)")
                } else {
                    base_title.to_owned()
                };
                actions.push(CodeAction {
                    title,
                    kind: Some(FIX_ALL),
                    edit: Some(edit(form, document, &lines, &[change])),
                    ..CodeAction::default()
                });
            }
        }
        Ok(actions.into_iter().map(CodeActionOrCommand::from).collect())
    }
}

fn collect_doc_plans(
    linted: &Linted,
    file: source::File<'_>,
    text: &str,
) -> Option<Vec<crate::fix_plan::plan::PlanItem>> {
    linted
        .analysis
        .found
        .iter()
        .any(|f| f.fix.is_none() && f.fix_plan.is_some())
        .then(|| {
            let cache = linted.workspace.scan_cache();
            crate::fix_plan::plan::extract_file_plans(
                &linted.workspace.root,
                file,
                text,
                &cache,
                &linted.workspace.settings,
            )
        })
}

struct QuickFixCtx<'a> {
    form: EditForm,
    document: &'a Document,
    linted: &'a Linted,
    lines: &'a Lines<'a>,
    file: source::File<'a>,
    plans: Option<&'a [crate::fix_plan::plan::PlanItem]>,
}

impl QuickFixCtx<'_> {
    fn push_plan_quick_fixes(
        &self,
        actions: &mut Vec<CodeAction>,
        found: &Found,
        marked: &Range<usize>,
        spec: &crate::fix_spec::FixPlanSpec,
    ) {
        if matches!(
            spec,
            crate::fix_spec::FixPlanSpec::RenameModule
                | crate::fix_spec::FixPlanSpec::DeleteOrphanedModule
                | crate::fix_spec::FixPlanSpec::DeleteUnreferencedDef
                | crate::fix_spec::FixPlanSpec::RefactorBrief { .. }
        ) {
            return;
        }
        let name = found.id().to_string();
        let Some(item) = self.plans.and_then(|items| {
            items
                .iter()
                .find(|p| p.range == found.range && p.rule == name)
        }) else {
            return;
        };
        for candidate in item.candidates.iter().take(4) {
            let Some(obj) = candidate.as_object() else {
                continue;
            };
            let params = obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            let answer = crate::fix_plan::plan::PlanAnswer {
                plan_id: item.plan_id.clone(),
                file_sha256: Some(item.file_sha256.clone()),
                params,
            };
            let Ok(after) = crate::fix_plan::plan_apply::apply_plan_in_memory(
                spec,
                self.file,
                &self.document.text,
                &found.range,
                &answer,
            ) else {
                continue;
            };
            if after == self.document.text {
                continue;
            }
            let summary = obj
                .iter()
                .filter(|(k, _)| k.as_str() != "fields")
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(", ");
            let change = changed_part(&self.document.text, &after);
            actions.push(CodeAction {
                title: format!("xpd: fix {name} ({summary})"),
                kind: Some(CodeActionKind::QUICKFIX),
                diagnostics: Some(vec![found_diagnostic(
                    &self.linted.workspace.catalog,
                    found,
                    lsp_range(self.lines, marked),
                )]),
                edit: Some(edit(self.form, self.document, self.lines, &[change])),
                is_preferred: Some(false),
                ..CodeAction::default()
            });
        }
    }
}

/// An edit that writes `changes` to `document`.
fn edit(
    form: EditForm,
    document: &Document,
    lines: &Lines<'_>,
    changes: &[Replacement],
) -> WorkspaceEdit {
    let edits: Vec<TextEdit> = changes
        .iter()
        .map(|change| TextEdit {
            range: lsp_range(lines, &change.range),
            new_text: change.text.clone(),
        })
        .collect();
    let uri = document.uri.clone();
    match form {
        EditForm::Versioned => WorkspaceEdit {
            document_changes: Some(DocumentChanges::Edits(vec![TextDocumentEdit {
                text_document: OptionalVersionedTextDocumentIdentifier {
                    uri,
                    version: document.version,
                },
                edits: edits.into_iter().map(OneOf::Left).collect(),
            }])),
            ..WorkspaceEdit::default()
        },
        EditForm::Plain => WorkspaceEdit {
            changes: Some(HashMap::from([(uri, edits)])),
            ..WorkspaceEdit::default()
        },
    }
}

fn append_structural_hints(
    hints_by_project: &HashMap<PathBuf, HashMap<PathBuf, Vec<Issue>>>,
    root: &Path,
    file_path: Option<&Path>,
    out: &mut Vec<Diagnostic>,
) {
    let Some(path) = file_path else {
        return;
    };
    let Some(project_hints) = hints_by_project.get(root) else {
        return;
    };
    let Some(file_issues) = project_hints.get(path) else {
        return;
    };
    for issue in file_issues {
        let line = u32::try_from(issue.position.map_or(0, |pos| pos.line.saturating_sub(1)))
            .unwrap_or(u32::MAX);
        let pos = lsp_types::Position::new(line, 0);
        let related_information: Vec<lsp_types::DiagnosticRelatedInformation> = issue
            .related
            .iter()
            .filter_map(|rel| {
                let rel_path = root.join(&rel.file);
                let uri = uri::from_path(&rel_path)?;
                let rel_line = u32::try_from(rel.position.map_or(0, |p| p.line.saturating_sub(1)))
                    .unwrap_or(u32::MAX);
                let rel_pos = lsp_types::Position::new(rel_line, 0);
                Some(lsp_types::DiagnosticRelatedInformation {
                    location: lsp_types::Location {
                        uri,
                        range: lsp_types::Range::new(rel_pos, rel_pos),
                    },
                    message: rel.message.clone(),
                })
            })
            .collect();
        let mut diag = diagnostic(
            issue,
            lsp_types::Range::new(pos, pos),
            issue.help.as_deref(),
        );
        diag.code = Some(NumberOrString::String(issue.id.to_string()));
        if !related_information.is_empty() {
            diag.related_information = Some(related_information);
        }
        out.push(diag);
    }
}
