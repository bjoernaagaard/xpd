//! Native in-process MCP `2026-07-28` server for `xpd` built on `rmcp`.
//!
//! Spawns a Tokio runtime only inside `xpd mcp`, keeping CLI commands synchronous while serving
//! MCP `2026-07-28` (`server/discover`, SEP-2640 embedded skills, SEP-2663 background tasks,
//! SEP-2549 caching, JSON Schema 2020-12 structured outputs, SEP-2322 MRTR roots, and opt-in
//! Streamable HTTP with bearer-token enforcement off loopback).

mod root;
mod surfaces;
mod tools;

use std::convert::Infallible;
use std::env;
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use clap::ValueEnum;
use http::{Request, Response, StatusCode, header};
use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use rmcp::ErrorData as McpError;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CancelTaskParams, CompleteRequestParams,
    CompleteResult, GetPromptRequestParams, GetPromptResponse, GetSkillRequestParams,
    GetSkillResult, GetTaskParams, GetTaskResult, Implementation, ListPromptsResult,
    ListResourceTemplatesResult, ListResourcesResult, ListSkillsResult, ListToolsResult,
    PaginatedRequestParams, ProtocolVersion, ReadResourceRequestParams, ReadResourceResponse,
    ServerCapabilities, ServerConfig, UpdateTaskParams,
};
use rmcp::service::{RequestContext, RoleServer, ServerInitializeError};
use rmcp::task_manager::TaskManager;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ServerHandler, ServiceExt as _};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tower_service::Service as _;

use self::root::{ProjectPolicy, ProjectRoot};
use self::surfaces::CatalogCache;

const WEBSITE_URL: &str = "https://xpd-docs.aagaardbs.workers.dev/";

/// Wire transport for `xpd mcp`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum McpTransport {
    #[default]
    Stdio,
    Http,
}

/// Runtime options for `xpd mcp`, resolved from CLI flags and environment variables.
#[derive(Debug, Clone)]
pub(crate) struct McpOptions {
    pub(crate) transport: McpTransport,
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) auth_token: Option<String>,
}

impl McpOptions {
    /// Resolves effective options using `XPD_MCP_ROOT`, `XPD_MCP_USE_CLIENT_ROOTS`, and `XPD_MCP_AUTH_TOKEN`.
    ///
    /// # Errors
    ///
    /// Returns an error if the root directory is invalid or HTTP security invariants are violated.
    pub(crate) fn resolve(
        root_flag: Option<PathBuf>,
        transport: McpTransport,
        host: String,
        port: u16,
    ) -> Result<(ProjectPolicy, Self)> {
        let auth_token = env::var("XPD_MCP_AUTH_TOKEN")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let env_root = env::var("XPD_MCP_ROOT")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from);
        let use_client_roots =
            env::var("XPD_MCP_USE_CLIENT_ROOTS").is_ok_and(|v| !v.trim().is_empty() && v != "0");

        let chosen_root = root_flag.or(env_root);
        let policy = if let Some(dir) = &chosen_root {
            ProjectPolicy::Fixed(ProjectRoot::at(dir)?)
        } else if use_client_roots {
            if transport == McpTransport::Http {
                bail!(
                    "HTTP transport requires a server-selected project root. Set --root or XPD_MCP_ROOT."
                );
            }
            ProjectPolicy::ClientRoots
        } else {
            let cwd = env::current_dir().context("xpd-mcp: failed to read working directory")?;
            ProjectPolicy::Fixed(ProjectRoot::at(&cwd)?)
        };

        if transport == McpTransport::Http && !is_loopback_host(&host) && auth_token.is_none() {
            bail!(
                "HTTP transport on non-loopback host '{host}' requires XPD_MCP_AUTH_TOKEN to authenticate clients."
            );
        }

        let opts = Self {
            transport,
            host,
            port,
            auth_token,
        };
        Ok((policy, opts))
    }
}

/// MCP `ServerHandler` implementation for `xpd`.
#[derive(Clone)]
struct XpdMcpServer {
    policy: Arc<ProjectPolicy>,
    tasks: Arc<TaskManager>,
    catalogs: Arc<CatalogCache>,
}

impl fmt::Debug for XpdMcpServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("XpdMcpServer")
            .field("policy", &self.policy)
            .field("running_tasks", &self.tasks.running_task_count())
            .finish_non_exhaustive()
    }
}

impl XpdMcpServer {
    fn new(
        policy: Arc<ProjectPolicy>,
        tasks: Arc<TaskManager>,
        catalogs: Arc<CatalogCache>,
    ) -> Self {
        Self {
            policy,
            tasks,
            catalogs,
        }
    }
}

impl ServerHandler for XpdMcpServer {
    fn get_info(&self) -> ServerConfig {
        let capabilities = ServerCapabilities::builder()
            .enable_tools()
            .enable_resources()
            .enable_prompts()
            .enable_completions()
            .enable_skills()
            .enable_tasks()
            .build();
        let mut info = Implementation::new("xpd", env!("XPD_BUILD_VERSION"));
        info.title = Some("xpd — Python Data & ML Linter".to_owned());
        info.website_url = Some(WEBSITE_URL.to_owned());
        let mut config = ServerConfig::new(capabilities)
            .with_server_info(info)
            .with_instructions(server_instructions());
        config.protocol_version = ProtocolVersion::LATEST;
        config
    }

    fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, McpError>> + Send + '_ {
        std::future::ready(Ok(tools::list_tools()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        tools::call_tool(request, context, &self.policy, &self.tasks).await
    }

    fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListResourcesResult, McpError>> + Send + '_ {
        std::future::ready(Ok(surfaces::list_resources()))
    }

    fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListResourceTemplatesResult, McpError>> + Send + '_ {
        std::future::ready(Ok(surfaces::list_resource_templates()))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        surfaces::read_resource(&request.uri, &self.policy, &context, &self.catalogs)
            .await
            .map(Into::into)
    }

    fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListPromptsResult, McpError>> + Send + '_ {
        std::future::ready(Ok(surfaces::list_prompts()))
    }

    fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<GetPromptResponse, McpError>> + Send + '_ {
        std::future::ready(surfaces::get_prompt(&request).map(Into::into))
    }

    async fn complete(
        &self,
        request: CompleteRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CompleteResult, McpError> {
        surfaces::complete(&request, &self.policy, &context, &self.catalogs).await
    }

    fn list_skills(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListSkillsResult, McpError>> + Send + '_ {
        std::future::ready(Ok(surfaces::list_skills()))
    }

    fn get_skill(
        &self,
        request: GetSkillRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<GetSkillResult, McpError>> + Send + '_ {
        std::future::ready(surfaces::get_skill(&request.uri))
    }

    fn get_task(
        &self,
        request: GetTaskParams,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<GetTaskResult, McpError>> + Send + '_ {
        std::future::ready(
            self.tasks
                .get_task(&request.task_id)
                .map(GetTaskResult::new),
        )
    }

    fn update_task(
        &self,
        request: UpdateTaskParams,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<(), McpError>> + Send + '_ {
        std::future::ready(
            self.tasks
                .update_task(&request.task_id, request.input_responses),
        )
    }

    fn cancel_task(
        &self,
        request: CancelTaskParams,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<(), McpError>> + Send + '_ {
        std::future::ready(self.tasks.cancel_task(&request.task_id))
    }
}

fn server_instructions() -> String {
    format!(
        "xpd lints Python for slow or wrong habits with pandas, NumPy, SciPy, scikit-learn, \
         scikit-lego, MAPIE, Category Encoders, linearmodels, arch, pymoo, plotly and Apache \
         Hamilton, and checks that a refactor keeps its result. Its commands run in your shell, \
         and this server adds what a command cannot do. Every path is relative to the project root.\n\n\
         - Before choosing a library, run `xpd find \"<task>\"`, then `xpd find <name>` with a \
           returned name. `xpd find Class.method` prints a method's parameters with their defaults.\n\
         - After you write or change Python, run `xpd check <paths>`. Fix every error. Fix a \
           warning unless you can say why the code is right. `xpd check <paths> --fix` writes safe \
           fixes, `xpd check <paths> --fix --unsafe-fixes` adds unsafe fixes, `xpd check <paths> \
           --strict-clean --format json` runs a read-only audit, and `xpd find <pack>/<rule>` \
           explains a rule.\n\
         - When you make, change or review a chart, table or view, install `xpv` and run \
           `xpv look <file>` or `xpv init`.\n\
         - For recorded data-science analysis workflows (`data-prep`, `time-series`, \
           `feature-engineering`, `modeling`, `math-opt`, `dspy`) or guided routing, install \
           `xpo` and run `xpo quest` or `xpo audit`.\n\
         - After you refactor data logic, run `xpd equiv <script.py> --since HEAD`. The refactor \
           is done when it prints `\"equivalent\": true`.\n\
         - To build a model from a data file, follow the `build_pipeline` prompt and call \
           `discovery_gate` on the files once the library is chosen.\n\
         - {} holds the workflows and style a linter cannot check.",
        surfaces::PRIMARY_SKILL_URI
    )
}

/// Runs the `xpd` MCP server on a dedicated Tokio runtime (stdio or Streamable HTTP).
///
/// # Errors
///
/// Returns an error if the Tokio runtime, transport binding, or server initialization fails.
pub(crate) fn run_mcp_server(policy: ProjectPolicy, options: McpOptions) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("xpd-mcp: failed to build tokio runtime")?;
    runtime.block_on(run_mcp_async(policy, options))
}

async fn run_mcp_async(policy: ProjectPolicy, options: McpOptions) -> Result<()> {
    let policy = Arc::new(policy);
    let tasks = Arc::new(TaskManager::new());
    let catalogs = Arc::new(CatalogCache::new());
    match options.transport {
        McpTransport::Stdio => {
            let server = XpdMcpServer::new(
                Arc::clone(&policy),
                Arc::clone(&tasks),
                Arc::clone(&catalogs),
            );
            match server.serve(rmcp::transport::stdio()).await {
                Ok(running) => {
                    let _ = running.waiting().await;
                    tasks.shutdown();
                    Ok(())
                }
                Err(ServerInitializeError::ConnectionClosed(_)) => {
                    tasks.shutdown();
                    Ok(())
                }
                Err(err) => {
                    tasks.shutdown();
                    Err(anyhow::anyhow!(
                        "xpd-mcp: stdio initialization failed: {err}"
                    ))
                }
            }
        }
        McpTransport::Http => run_http_server(policy, tasks, catalogs, &options).await,
    }
}

async fn run_http_server(
    policy: Arc<ProjectPolicy>,
    tasks: Arc<TaskManager>,
    catalogs: Arc<CatalogCache>,
    options: &McpOptions,
) -> Result<()> {
    let bind_addr = format!("{}:{}", options.host, options.port);
    let listener = TcpListener::bind(&bind_addr)
        .await
        .with_context(|| format!("xpd-mcp: failed to bind HTTP listener on {bind_addr}"))?;
    let local: SocketAddr = listener.local_addr()?;
    eprintln!("xpd mcp Streamable HTTP listening on http://{local}/mcp");

    let ct = CancellationToken::new();
    let config = StreamableHttpServerConfig::default().with_cancellation_token(ct.child_token());
    let factory_policy = Arc::clone(&policy);
    let factory_tasks = Arc::clone(&tasks);
    let factory_catalogs = Arc::clone(&catalogs);
    let service = Arc::new(StreamableHttpService::new(
        move || {
            Ok(XpdMcpServer::new(
                Arc::clone(&factory_policy),
                Arc::clone(&factory_tasks),
                Arc::clone(&factory_catalogs),
            ))
        },
        Arc::new(LocalSessionManager::default()),
        config,
    ));
    let auth_token = options.auth_token.clone().map(Arc::<str>::from);

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                ct.cancel();
                tasks.shutdown();
                return Ok(());
            }
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let svc = Arc::clone(&service);
                let token = auth_token.clone();
                tokio::spawn(async move {
                    let io = TokioIo::new(stream);
                    let handler = service_fn(move |req: Request<Incoming>| {
                        let svc = Arc::clone(&svc);
                        let token = token.clone();
                        async move { handle_http_request(req, svc, token).await }
                    });
                    let _ = http1::Builder::new().serve_connection(io, handler).await;
                });
            }
        }
    }
}

async fn handle_http_request(
    req: Request<Incoming>,
    service: Arc<StreamableHttpService<XpdMcpServer, LocalSessionManager>>,
    auth_token: Option<Arc<str>>,
) -> Result<Response<http_body_util::combinators::BoxBody<Bytes, Infallible>>, Infallible> {
    if let Some(expected) = auth_token.as_deref()
        && !authorized(req.headers(), expected)
    {
        return Ok(plain_response(
            StatusCode::UNAUTHORIZED,
            "xpd-mcp: missing or invalid Bearer token",
        ));
    }
    if req.uri().path() != "/mcp" {
        return Ok(plain_response(
            StatusCode::NOT_FOUND,
            "xpd-mcp: POST/GET/DELETE /mcp",
        ));
    }
    let mut svc = (*service).clone();
    match svc.call(req).await {
        Ok(resp) => Ok(resp),
        Err(err) => Ok(plain_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("xpd-mcp: http service error: {err}"),
        )),
    }
}

fn plain_response(
    status: StatusCode,
    body: impl Into<Bytes>,
) -> Response<http_body_util::combinators::BoxBody<Bytes, Infallible>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Full::new(body.into()).boxed())
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::new()).boxed()))
}

fn authorized(headers: &http::HeaderMap, expected: &str) -> bool {
    let Some(actual) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
    else {
        return false;
    };
    constant_time_eq(actual.as_bytes(), expected.as_bytes())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&a, &b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

fn is_loopback_host(host: &str) -> bool {
    let cleaned = host.trim().trim_start_matches('[').trim_end_matches(']');
    if cleaned.eq_ignore_ascii_case("localhost") {
        return true;
    }
    cleaned.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}
