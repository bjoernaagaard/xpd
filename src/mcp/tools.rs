//! Typed in-process MCP tools for `xpd`: `fix_plan`, `fix_apply_plan`, and `discovery_gate`
//! with JSON Schema 2020-12 input/output schemas and SEP-2663 async background tasks.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use rmcp::ErrorData as McpError;
use rmcp::RoleServer;
use rmcp::handler::server::tool::schema_for_type;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, CreateTaskResult, InputRequiredResult,
    InputResponses, ListToolsResult, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::task_manager::{TaskExit, TaskManager, TaskOptions};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::catalog::Filters;
use crate::fix_plan::plan::{AnswerBundle, PlanAnswer, PlanBundle, collect_plans};
use crate::fix_plan::plan_apply::{ApplyPlanReport, apply_answers};
use crate::index::{self, CallableKind, Entry, Kind};
use crate::mcp::root::{ProjectPolicy, ProjectRoot, RootResolution};
use crate::python_ast::{dotted, imports_of};
use crate::syntax::{self, Node};

#[derive(Debug, Deserialize, JsonSchema)]
struct FixPlanInput {
    /// Python files or directories inside the project root (defaults to `.`).
    #[serde(default)]
    paths: Option<Vec<String>>,
    /// Optional rule or package selectors passed via `--rule`.
    #[serde(default)]
    rules: Option<Vec<String>>,
    /// When true and the client supports SEP-2663 tasks, run asynchronously and return a task handle.
    #[serde(default)]
    background: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FixApplyPlanInput {
    /// List of `PlanAnswer` entries filling holes returned by `fix_plan`.
    answers: Vec<PlanAnswer>,
    /// Python files or directories inside the project root (defaults to `.`).
    #[serde(default)]
    paths: Option<Vec<String>>,
    /// Optional rule or package selectors passed via `--rule`.
    #[serde(default)]
    rules: Option<Vec<String>>,
    /// When true and the client supports SEP-2663 tasks, run asynchronously and return a task handle.
    #[serde(default)]
    background: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ApiMember {
    name: String,
    #[serde(default)]
    parameters: Vec<String>,
    #[serde(default)]
    parameters_written: Vec<String>,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    property: bool,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct DiscoveryEntry {
    kind: String,
    package: String,
    name: String,
    callable: Option<CallableKind>,
    #[serde(default)]
    parameters: Vec<String>,
    #[serde(default)]
    parameters_written: Vec<String>,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    members: Vec<ApiMember>,
    #[serde(default)]
    rules: Vec<String>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
struct DiscoveryMatches {
    #[serde(default)]
    symbols: Vec<DiscoveryEntry>,
    #[serde(default)]
    rules: Vec<DiscoveryEntry>,
    #[serde(default)]
    recipes: Vec<DiscoveryEntry>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

impl DiscoveryMatches {
    fn entries(&self) -> impl Iterator<Item = &DiscoveryEntry> {
        self.symbols.iter().chain(&self.rules).chain(&self.recipes)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct DiscoveryQuestion {
    /// The task, as it was given to find.
    task: String,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct DiscoveryChoice {
    /// The selected candidate's exact name.
    name: String,
    /// Why this candidate fits the task.
    reason: String,
    /// Indexed callable symbols the code must call, including a recipe's symbols.
    symbols: Vec<String>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct Discovery {
    question: DiscoveryQuestion,
    candidates: DiscoveryMatches,
    choice: DiscoveryChoice,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct DiscoveryGateInput {
    /// The Python files or folders to check, inside the project root.
    paths: Vec<String>,
    /// The search, the entries read and the choice, as the agent recorded them.
    discovery: Discovery,
}

#[derive(Debug, Serialize, JsonSchema)]
struct Gate {
    name: String,
    stage: &'static str,
    evidence: Vec<&'static str>,
    passed: bool,
    detail: String,
}

#[derive(Debug, Serialize, JsonSchema)]
struct DiscoveryProof {
    discovery: Discovery,
    paths: Vec<String>,
    gate: Gate,
}

fn reads_annotations(title: &str) -> ToolAnnotations {
    ToolAnnotations::with_title(title)
        .read_only(true)
        .destructive(false)
        .idempotent(true)
        .open_world(false)
}

fn edits_files_annotations() -> ToolAnnotations {
    ToolAnnotations::with_title("Apply Parameterized Fix Plans")
        .read_only(false)
        .destructive(false)
        .idempotent(false)
        .open_world(false)
}

/// Builds the `tools/list` catalog with JSON Schema 2020-12 input and output schemas.
pub(crate) fn list_tools() -> ListToolsResult {
    let tools = vec![
        Tool::new(
            "fix_plan",
            "Extract typed-hole fix plans with static AST and workspace evidence.",
            schema_for_type::<FixPlanInput>(),
        )
        .with_title("Extract Parameterized Fix Plans")
        .with_output_schema::<PlanBundle>()
        .with_annotations(reads_annotations("Extract Parameterized Fix Plans")),
        Tool::new(
            "fix_apply_plan",
            "Apply answered fix plans atomically through xpd's libcst validator and rollback journal.",
            schema_for_type::<FixApplyPlanInput>(),
        )
        .with_title("Apply Parameterized Fix Plans")
        .with_output_schema::<ApplyPlanReport>()
        .with_annotations(edits_files_annotations()),
        Tool::new(
            "discovery_gate",
            "Read Python files and check direct imported calls in the chosen symbols' modules. \
             Resolve import aliases and ask `xpd find --exact` for each direct call's dotted name. \
             Require every chosen symbol to be called and every literal keyword to occur in the \
             index's parameter list. Fail on unknown names and ** arguments. Reject a keyword \
             matching a positional-only parameter if the signature has no **kwargs. Run before equiv. \
             This is a source spelling check, not Python name or type resolution. It runs no project \
             code and imports no library.",
            schema_for_type::<DiscoveryGateInput>(),
        )
        .with_title("Check Discovery API Calls")
        .with_output_schema::<DiscoveryProof>()
        .with_annotations(reads_annotations("Check Discovery API Calls")),
    ];
    ListToolsResult::with_all_items(tools)
}

/// Dispatches `tools/call` with root sandboxing, in-process execution, and SEP-2663 tasks.
pub(crate) async fn call_tool(
    request: CallToolRequestParams,
    context: RequestContext<RoleServer>,
    policy: &ProjectPolicy,
    tasks: &Arc<TaskManager>,
) -> Result<CallToolResponse, McpError> {
    let args = Value::Object(request.arguments.unwrap_or_default());
    let responses = request.input_responses.as_ref();

    match request.name.as_ref() {
        "fix_plan" => {
            let input: FixPlanInput = parse_args(args)?;
            let root = match resolve_or_return(policy, &context, responses).await? {
                RootStep::Ready(r) => r,
                RootStep::NeedInput(res) => return Ok(CallToolResponse::InputRequired(res)),
            };
            run_fix_plan(&root, input, &context, tasks).await
        }
        "fix_apply_plan" => {
            let input: FixApplyPlanInput = parse_args(args)?;
            let root = match resolve_or_return(policy, &context, responses).await? {
                RootStep::Ready(r) => r,
                RootStep::NeedInput(res) => return Ok(CallToolResponse::InputRequired(res)),
            };
            run_fix_apply_plan(&root, input, &context, tasks).await
        }
        "discovery_gate" => {
            let input: DiscoveryGateInput = parse_args(args)?;
            validate_discovery(&input.discovery)?;
            let root = match resolve_or_return(policy, &context, responses).await? {
                RootStep::Ready(r) => r,
                RootStep::NeedInput(res) => return Ok(CallToolResponse::InputRequired(res)),
            };
            run_discovery_gate(&root, input).await
        }
        other => Err(McpError::new(
            rmcp::model::ErrorCode::METHOD_NOT_FOUND,
            format!("xpd-mcp: unknown tool '{other}'"),
            None,
        )),
    }
}

enum RootStep {
    Ready(ProjectRoot),
    NeedInput(InputRequiredResult),
}

async fn resolve_or_return(
    policy: &ProjectPolicy,
    context: &RequestContext<RoleServer>,
    responses: Option<&InputResponses>,
) -> Result<RootStep, McpError> {
    match policy.resolve(context, responses).await {
        Ok(RootResolution::Ready(root)) => Ok(RootStep::Ready(root)),
        Ok(RootResolution::InputRequired(req)) => Ok(RootStep::NeedInput(req)),
        Err(err) => Err(McpError::invalid_params(err.to_string(), None)),
    }
}

async fn run_fix_plan(
    root: &ProjectRoot,
    input: FixPlanInput,
    context: &RequestContext<RoleServer>,
    tasks: &Arc<TaskManager>,
) -> Result<CallToolResponse, McpError> {
    let raw_paths = input.paths.unwrap_or_else(|| vec![".".to_owned()]);
    let resolved = match root.all_inside(&raw_paths) {
        Ok(paths) => paths,
        Err(err) => return Ok(CallToolResponse::Complete(tool_error(&err))),
    };
    let root_path = root.path().to_path_buf();
    let path_bufs: Vec<PathBuf> = resolved.iter().map(PathBuf::from).collect();
    let filters = Filters {
        rules: input.rules.unwrap_or_default(),
        severity: None,
    };

    if input.background && client_supports_tasks(context) {
        let task = tasks.spawn(
            TaskOptions::new().with_status_message("Extracting xpd fix plans"),
            move |task_ctx| {
                Box::pin(async move {
                    if task_ctx.is_cancel_requested() {
                        return Err(TaskExit::Cancelled);
                    }
                    let res = tokio::task::spawn_blocking(move || {
                        collect_plans(&root_path, None, &filters, &path_bufs)
                    })
                    .await
                    .map_err(|err| {
                        TaskExit::Error(McpError::internal_error(err.to_string(), None))
                    })?;
                    result_to_tool(res).map_err(TaskExit::Error)
                })
            },
        );
        return Ok(CallToolResponse::Task(CreateTaskResult::new(task)));
    }

    let res =
        tokio::task::spawn_blocking(move || collect_plans(&root_path, None, &filters, &path_bufs))
            .await
            .map_err(|err| McpError::internal_error(err.to_string(), None))?;
    Ok(CallToolResponse::Complete(result_to_tool(res)?))
}

async fn run_fix_apply_plan(
    root: &ProjectRoot,
    input: FixApplyPlanInput,
    context: &RequestContext<RoleServer>,
    tasks: &Arc<TaskManager>,
) -> Result<CallToolResponse, McpError> {
    let raw_paths = input.paths.unwrap_or_else(|| vec![".".to_owned()]);
    let resolved = match root.all_inside(&raw_paths) {
        Ok(paths) => paths,
        Err(err) => return Ok(CallToolResponse::Complete(tool_error(&err))),
    };
    let root_path = root.path().to_path_buf();
    let path_bufs: Vec<PathBuf> = resolved.iter().map(PathBuf::from).collect();
    let filters = Filters {
        rules: input.rules.unwrap_or_default(),
        severity: None,
    };
    let bundle = AnswerBundle {
        answers: input.answers,
    };

    if input.background && client_supports_tasks(context) {
        let task = tasks.spawn(
            TaskOptions::new().with_status_message("Applying xpd fix plans"),
            move |task_ctx| {
                Box::pin(async move {
                    if task_ctx.is_cancel_requested() {
                        return Err(TaskExit::Cancelled);
                    }
                    let res = tokio::task::spawn_blocking(move || {
                        apply_answers(&root_path, None, &filters, &path_bufs, &bundle)
                    })
                    .await
                    .map_err(|err| {
                        TaskExit::Error(McpError::internal_error(err.to_string(), None))
                    })?;
                    result_to_tool(res).map_err(TaskExit::Error)
                })
            },
        );
        return Ok(CallToolResponse::Task(CreateTaskResult::new(task)));
    }

    let res = tokio::task::spawn_blocking(move || {
        apply_answers(&root_path, None, &filters, &path_bufs, &bundle)
    })
    .await
    .map_err(|err| McpError::internal_error(err.to_string(), None))?;
    Ok(CallToolResponse::Complete(result_to_tool(res)?))
}

fn validate_discovery(discovery: &Discovery) -> Result<(), McpError> {
    if discovery.question.task.is_empty() {
        return Err(McpError::invalid_params(
            "xpd-mcp: validation error: discovery.question.task must not be empty",
            None,
        ));
    }
    if discovery.choice.name.is_empty() {
        return Err(McpError::invalid_params(
            "xpd-mcp: validation error: discovery.choice.name must not be empty",
            None,
        ));
    }
    if discovery.choice.reason.is_empty() {
        return Err(McpError::invalid_params(
            "xpd-mcp: validation error: discovery.choice.reason must not be empty",
            None,
        ));
    }
    if discovery.choice.symbols.is_empty() {
        return Err(McpError::invalid_params(
            "xpd-mcp: validation error: discovery.choice.symbols must contain at least one symbol",
            None,
        ));
    }
    Ok(())
}

async fn run_discovery_gate(
    root: &ProjectRoot,
    input: DiscoveryGateInput,
) -> Result<CallToolResponse, McpError> {
    let resolved = match root.all_inside(&input.paths) {
        Ok(paths) => paths,
        Err(err) => return Ok(CallToolResponse::Complete(tool_error(&err))),
    };
    let root_path = root.path().to_path_buf();
    let res = tokio::task::spawn_blocking(move || {
        let gate = inspect_calls(&root_path, &resolved, &input.discovery)?;
        Ok::<DiscoveryProof, anyhow::Error>(DiscoveryProof {
            discovery: input.discovery,
            paths: resolved,
            gate,
        })
    })
    .await
    .map_err(|err| McpError::internal_error(err.to_string(), None))?;
    Ok(CallToolResponse::Complete(result_to_tool(res)?))
}

fn choice_problems(discovery: &Discovery) -> Vec<String> {
    let choice = &discovery.choice;
    let mut failures = Vec::new();
    let selected = discovery
        .candidates
        .entries()
        .find(|entry| entry.name == choice.name);
    if selected.is_none() {
        failures.push(format!(
            "{} is not among the recorded candidates.",
            choice.name
        ));
    }
    if let Some(entry) = selected
        && entry.kind == "symbol"
        && !choice.symbols.contains(&choice.name)
    {
        failures
            .push("The chosen symbol must be listed among the symbols the code calls.".to_owned());
    }
    failures
}

fn collect_module_imports(root: &Node<'_>) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for node in root.dfs() {
        if matches!(
            node.kind().as_ref(),
            "import_statement" | "import_from_statement"
        ) {
            for (bound, full) in imports_of(&node) {
                names.insert(bound, full);
            }
        }
    }
    names
}

fn keyword_problems(call: &Node<'_>, entry: &Entry, place: &str) -> Vec<String> {
    let mut failures = Vec::new();
    let mut positional_only = BTreeSet::new();
    let accepts_kwargs = entry
        .parameters_written
        .iter()
        .any(|part| part.starts_with("**"));
    if !accepts_kwargs
        && let Some(end) = entry.parameters_written.iter().position(|part| part == "/")
    {
        for param in entry.parameters.iter().take(end) {
            positional_only.insert(param.as_str());
        }
    }
    let Some(arguments) = call.field("arguments") else {
        return failures;
    };
    for arg in arguments.named_children() {
        match arg.kind().as_ref() {
            "dictionary_splat" => {
                failures.push(format!(
                    "{place} {} has ** arguments whose names are unseen.",
                    entry.name
                ));
            }
            "keyword_argument" => {
                let Some(kw_node) = arg.field("name") else {
                    continue;
                };
                let kw = kw_node.text();
                if !entry.parameters.iter().any(|param| param == kw.as_ref()) {
                    failures.push(format!(
                        "{place} {} has no indexed parameter {kw}.",
                        entry.name
                    ));
                } else if positional_only.contains(kw.as_ref()) {
                    failures.push(format!(
                        "{place} {} has a positional-only parameter {kw}.",
                        entry.name
                    ));
                }
            }
            _ => {}
        }
    }
    failures
}

fn is_indexed_callable_symbol(entry: &Entry) -> bool {
    entry.kind == Kind::Symbol && !matches!(entry.callable, None | Some(CallableKind::Property))
}

fn inspect_calls(root: &Path, paths: &[String], discovery: &Discovery) -> Result<Gate> {
    let choice = &discovery.choice;
    let mut failures = choice_problems(discovery);
    let modules: BTreeSet<&str> = choice
        .symbols
        .iter()
        .filter_map(|name| name.rsplit_once('.').map(|(module, _)| module))
        .collect();
    let library = index::load_with_discovered_at(root, &[])?;
    let mut used = BTreeSet::new();
    let mut checked: usize = 0;

    for path in paths {
        let full_path = root.join(path);
        let source = match fs::read_to_string(&full_path) {
            Ok(text) => text,
            Err(err) => {
                failures.push(format!("Cannot parse {path}. {err}"));
                continue;
            }
        };
        if let Err(err) = libcst_native::parse_module(&source, None) {
            failures.push(format!("Cannot parse {path}. {err}"));
            continue;
        }
        let tree = syntax::parse(&source);
        let top = tree.root();
        let names = collect_module_imports(&top);
        for node in top.dfs() {
            if node.kind() != "call" {
                continue;
            }
            let Some(func) = node.field("function") else {
                continue;
            };
            let Some(raw_name) = dotted(&func) else {
                continue;
            };
            let (head, tail) = match raw_name.split_once('.') {
                Some((h, t)) => (h, Some(t)),
                None => (raw_name.as_str(), None),
            };
            let Some(imported) = names.get(head) else {
                continue;
            };
            let resolved_name = match tail {
                Some(rest) => format!("{imported}.{rest}"),
                None => imported.clone(),
            };
            let module = resolved_name
                .rsplit_once('.')
                .map_or(resolved_name.as_str(), |(m, _)| m);
            if !modules.contains(module) {
                continue;
            }
            let place = format!("{path}:{}", node.start_pos().line() + 1);
            let Ok(Some(entry)) = index::api(&library, &resolved_name) else {
                failures.push(format!(
                    "{place} {resolved_name} is not known to xpd find --exact."
                ));
                continue;
            };
            if entry.name != resolved_name || !is_indexed_callable_symbol(&entry) {
                failures.push(format!(
                    "{place} {resolved_name} is not an indexed callable symbol."
                ));
                continue;
            }
            used.insert(resolved_name);
            checked += 1;
            failures.extend(keyword_problems(&node, &entry, &place));
        }
    }

    for sym in &choice.symbols {
        if !used.contains(sym.as_str()) {
            failures.push(format!("No direct imported call to {sym}."));
        }
    }

    let passed = failures.is_empty();
    let detail = if passed {
        format!(
            "Checked {checked} direct imported calls for indexed callable names and literal \
             keyword names in xpd find --exact parameter lists. No code was run."
        )
    } else {
        failures.join(" ")
    };

    Ok(Gate {
        name: "indexed-api-calls".to_owned(),
        stage: "discovery",
        evidence: vec!["api", "source"],
        passed,
        detail,
    })
}

fn client_supports_tasks(context: &RequestContext<RoleServer>) -> bool {
    context
        .client_capabilities()
        .is_some_and(|caps| caps.supports_tasks())
}

fn parse_args<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, McpError> {
    serde_json::from_value(args)
        .map_err(|err| McpError::invalid_params(format!("xpd-mcp: validation error: {err}"), None))
}

fn structured_ok<T: Serialize>(value: &T) -> Result<CallToolResult, McpError> {
    let json_val = serde_json::to_value(value)
        .map_err(|err| McpError::internal_error(err.to_string(), None))?;
    Ok(CallToolResult::structured(json_val))
}

fn tool_error(err: &anyhow::Error) -> CallToolResult {
    CallToolResult::structured_error(json!({ "error": err.to_string() }))
}

fn result_to_tool<T: Serialize>(res: Result<T>) -> Result<CallToolResult, McpError> {
    match res {
        Ok(val) => structured_ok(&val),
        Err(err) => Ok(tool_error(&err)),
    }
}
