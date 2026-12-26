//! Drive real stdio and HTTP JSON-RPC against `xpd lsp` and native `xpd mcp`.
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tempfile::TempDir;

const XPD: &str = env!("CARGO_BIN_EXE_xpd");
const EXPECTED_MCP_TOOLS: &[&str] = &[
    "check",
    "fix",
    "fix_plan",
    "fix_apply_plan",
    "audit",
    "map",
    "index",
    "find",
    "catalog",
    "equiv",
    "discovery_gate",
];
const SUBSCRIPTION_DEADLINE: Duration = Duration::from_secs(15);
const EDIT_MCP_TOOLS: &[&str] = &["fix", "fix_apply_plan", "index"];
const CLI_ONLY_COMMANDS: &[&str] = &["commands", "completions", "lsp", "mcp"];
const EXPECTED_MCP_PROMPTS: &[&str] = &[
    "lint_and_fix",
    "review",
    "refactor_data_logic",
    "build_pipeline",
];

fn meta_2026() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "xpd-protocol-gate", "version": "1.0"},
        "io.modelcontextprotocol/clientCapabilities": {
            "extensions": {"io.modelcontextprotocol/tasks": {}},
            "roots": {}
        }
    })
}

fn file_uri(path: &Path) -> String {
    format!("file://{}", path.display())
}

fn write_file(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, text).unwrap();
}

fn sample_root() -> TempDir {
    let dir = TempDir::new().unwrap();
    write_file(
        &dir.path().join("sample.py"),
        "import pandas as pd\ndf = pd.DataFrame({'a': [1, 2]})\ntotal = df['a'].sum()\n",
    );
    dir
}

fn clean_env(cmd: &mut Command) {
    cmd.env_remove("XPD_MCP_ROOT")
        .env_remove("XPD_MCP_USE_CLIENT_ROOTS")
        .env_remove("XPD_MCP_AUTH_TOKEN")
        .env_remove("XPD_MCP_ALLOWED_HOSTS")
        .env_remove("XPD_MCP_ALLOWED_ORIGINS");
}

fn wait_child(mut child: Child, timeout: Duration) -> Option<i32> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status.code().unwrap_or(-1));
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct LspClient {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<Value>,
    next_id: u64,
}

impl LspClient {
    fn spawn(cwd: &Path) -> Self {
        let mut child = Command::new(XPD)
            .arg("lsp")
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut length: Option<usize> = None;
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => return,
                        Ok(_) => {}
                    }
                    let trimmed = line.trim_end();
                    if trimmed.is_empty() {
                        break;
                    }
                    if let Some(rest) = trimmed
                        .to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(str::to_owned)
                    {
                        length = rest.trim().parse().ok();
                    }
                }
                let Some(length) = length else { return };
                let mut body = vec![0u8; length];
                if reader.read_exact(&mut body).is_err() {
                    return;
                }
                let Ok(value) = serde_json::from_slice(&body) else {
                    return;
                };
                if tx.send(value).is_err() {
                    return;
                }
            }
        });
        Self {
            child,
            stdin: Some(stdin),
            rx,
            next_id: 1,
        }
    }

    fn send(&mut self, payload: &Value) {
        let body = serde_json::to_vec(payload).unwrap();
        let stdin = self.stdin.as_mut().unwrap();
        write!(stdin, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
        stdin.write_all(&body).unwrap();
        stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: &Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        id
    }

    fn notify(&mut self, method: &str, params: &Value) {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn read_message(&self, timeout: Duration) -> Value {
        self.rx
            .recv_timeout(timeout)
            .expect("timed out waiting for LSP message")
    }

    fn wait_for_response(&self, req_id: u64) -> Value {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "timed out waiting for LSP response");
            let msg = self.read_message(remaining.max(Duration::from_millis(100)));
            if msg.get("id").and_then(Value::as_u64) == Some(req_id)
                && (msg.get("result").is_some() || msg.get("error").is_some())
            {
                return msg;
            }
        }
    }

    fn wait_for_diagnostics(&self, uri: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out waiting for LSP diagnostics"
            );
            let msg = self.read_message(remaining.max(Duration::from_millis(100)));
            if msg.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics")
                && msg.pointer("/params/uri").and_then(Value::as_str) == Some(uri)
            {
                return msg["params"].clone();
            }
        }
    }

    fn close(mut self) -> i32 {
        drop(self.stdin.take());
        wait_child(self.child, Duration::from_secs(10)).expect("LSP server did not exit")
    }
}

struct McpClient {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<Value>,
    next_id: u64,
}

impl McpClient {
    fn spawn(args: &[String], cwd: &Path, configure: &dyn Fn(&mut Command)) -> Self {
        let mut cmd = Command::new(XPD);
        cmd.args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        configure(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let Ok(line) = line else { return };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                    return;
                };
                if tx.send(value).is_err() {
                    return;
                }
            }
        });
        Self {
            child,
            stdin: Some(stdin),
            rx,
            next_id: 1,
        }
    }

    fn stdio(root: &Path) -> Self {
        Self::spawn(
            &[
                "mcp".to_owned(),
                "--root".to_owned(),
                root.display().to_string(),
            ],
            root,
            &clean_env,
        )
    }

    fn send(&mut self, payload: &Value) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{}", serde_json::to_string(payload).unwrap()).unwrap();
        stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Option<Value>, v2026: bool) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let mut payload = params.unwrap_or_else(|| json!({}));
        if v2026 {
            payload["_meta"] = meta_2026();
        }
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": payload}));
        id
    }

    fn notify(&mut self, method: &str) {
        self.send(&json!({"jsonrpc": "2.0", "method": method}));
    }

    fn wait_for_response(&self, req_id: u64, timeout: Duration) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "timed out waiting for MCP response");
            let msg = self
                .rx
                .recv_timeout(remaining.max(Duration::from_millis(100)))
                .expect("timed out waiting for MCP message");
            if msg.get("id").and_then(Value::as_u64) == Some(req_id)
                && (msg.get("result").is_some() || msg.get("error").is_some())
            {
                return msg;
            }
        }
    }

    fn listen(&mut self, notifications: &Value) -> u64 {
        self.request(
            "subscriptions/listen",
            Some(json!({"notifications": notifications})),
            true,
        )
    }

    fn next_on_subscription(&self, listen_id: u64) -> Value {
        let deadline = Instant::now() + SUBSCRIPTION_DEADLINE;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let msg = self.rx.recv_timeout(remaining).unwrap_or_else(|err| {
                panic!("MCP subscription {listen_id} sent nothing in time: {err}")
            });
            if subscription_id(&msg) == Some(listen_id)
                || msg.get("id").and_then(Value::as_u64) == Some(listen_id)
            {
                return msg;
            }
        }
    }

    fn call(&mut self, method: &str, params: Option<Value>) -> Value {
        self.call_inner(method, params, true, Duration::from_secs(15))
    }

    fn call_no_meta(&mut self, method: &str, params: Option<Value>) -> Value {
        self.call_inner(method, params, false, Duration::from_secs(15))
    }

    fn call_timeout(&mut self, method: &str, params: Option<Value>, timeout: Duration) -> Value {
        self.call_inner(method, params, true, timeout)
    }

    fn call_inner(
        &mut self,
        method: &str,
        params: Option<Value>,
        v2026: bool,
        timeout: Duration,
    ) -> Value {
        let id = self.request(method, params, v2026);
        self.wait_for_response(id, timeout)
    }

    fn close(mut self) -> i32 {
        drop(self.stdin.take());
        wait_child(self.child, Duration::from_secs(10)).expect("MCP server did not exit")
    }
}

fn is_mcp_error(resp: &Value) -> bool {
    resp.get("error").is_some()
        || resp
            .pointer("/result/isError")
            .and_then(Value::as_bool)
            .unwrap_or(false)
}

fn mcp_error_text(resp: &Value) -> String {
    if let Some(message) = resp.pointer("/error/message").and_then(Value::as_str) {
        return message.to_owned();
    }
    let mut parts = Vec::new();
    if let Some(content) = resp.pointer("/result/content").and_then(Value::as_array) {
        for part in content {
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                parts.push(text.to_owned());
            }
        }
    }
    parts.join(" ")
}

fn tool_call(client: &mut McpClient, name: &str, arguments: &Value) -> Value {
    client.call(
        "tools/call",
        Some(json!({"name": name, "arguments": arguments})),
    )
}

fn tool_call_timeout(client: &mut McpClient, name: &str, arguments: &Value) -> Value {
    client.call_timeout(
        "tools/call",
        Some(json!({"name": name, "arguments": arguments})),
        Duration::from_secs(20),
    )
}

#[test]
fn lsp_session() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let dirty_text = "import pandas as pd\ndf = pd.DataFrame({'a': [1, 2]})\nfor i, row in df.iterrows():\n    print(i, row)\n";
    let sample = root.join("bad.py");
    write_file(&sample, dirty_text);
    let uri = file_uri(&sample);
    let mut client = LspClient::spawn(root);
    let init_id = client.request(
        "initialize",
        &json!({"processId": std::process::id(), "rootUri": file_uri(root), "capabilities": {}}),
    );
    let init_resp = client.wait_for_response(init_id);
    assert!(
        init_resp.get("error").is_none(),
        "LSP initialize failed: {init_resp}"
    );
    assert_eq!(
        init_resp
            .pointer("/result/serverInfo/name")
            .and_then(Value::as_str),
        Some("xpd"),
        "LSP initialize serverInfo.name mismatch: {init_resp}"
    );
    client.notify("initialized", &json!({}));
    client.notify(
        "textDocument/didOpen",
        &json!({"textDocument": {"uri": uri, "languageId": "python", "version": 1, "text": dirty_text}}),
    );
    let opened = client.wait_for_diagnostics(&uri);
    assert!(
        opened
            .get("diagnostics")
            .and_then(Value::as_array)
            .is_some_and(|diags| !diags.is_empty()),
        "LSP didOpen produced no diagnostics for dirty pandas.iterrows file"
    );
    client.notify(
        "textDocument/didChange",
        &json!({
            "textDocument": {"uri": uri, "version": 2},
            "contentChanges": [{
                "range": {"start": {"line": 2, "character": 0}, "end": {"line": 4, "character": 0}},
                "text": "total = df['a'].sum()\n"
            }]
        }),
    );
    let changed = client.wait_for_diagnostics(&uri);
    assert!(
        changed
            .get("diagnostics")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty),
        "LSP incremental didChange left unexpected diagnostics: {changed}"
    );
    client.notify(
        "textDocument/didClose",
        &json!({"textDocument": {"uri": uri}}),
    );
    let closed = client.wait_for_diagnostics(&uri);
    assert!(
        closed
            .get("diagnostics")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty),
        "LSP didClose did not clear diagnostics: {closed}"
    );
    let bad_id = client.request(
        "textDocument/hover",
        &json!({"textDocument": {"uri": "not a valid uri"}, "position": {"line": 0, "character": 0}}),
    );
    let bad_resp = client.wait_for_response(bad_id);
    assert_eq!(
        bad_resp.pointer("/error/code").and_then(Value::as_i64),
        Some(-32602),
        "LSP invalid URI hover must return -32602 (InvalidParams): {bad_resp}"
    );
    let unknown_id = client.request("xpd/nonexistentMethod", &json!({}));
    let unknown_resp = client.wait_for_response(unknown_id);
    assert_eq!(
        unknown_resp.pointer("/error/code").and_then(Value::as_i64),
        Some(-32601),
        "LSP unknown method must return -32601 (MethodNotFound): {unknown_resp}"
    );
    let shutdown_id = client.request("shutdown", &Value::Null);
    let shutdown_resp = client.wait_for_response(shutdown_id);
    assert!(
        shutdown_resp.get("error").is_none(),
        "LSP shutdown returned error: {shutdown_resp}"
    );
    let post_id = client.request(
        "textDocument/hover",
        &json!({"textDocument": {"uri": uri}, "position": {"line": 0, "character": 0}}),
    );
    let post_resp = client.wait_for_response(post_id);
    assert_eq!(
        post_resp.pointer("/error/code").and_then(Value::as_i64),
        Some(-32600),
        "LSP post-shutdown request must return -32600: {post_resp}"
    );
    client.notify("exit", &Value::Null);
    assert_eq!(client.close(), 0, "LSP must exit 0 after shutdown+exit");
}

fn check_discover(client: &mut McpClient) {
    let disc_resp = client.call("server/discover", None);
    assert!(
        disc_resp.get("error").is_none(),
        "MCP server/discover failed: {disc_resp}"
    );
    let disc = disc_resp.get("result").unwrap();
    assert_eq!(
        disc.pointer("/_meta/io.modelcontextprotocol~1serverInfo/name")
            .or_else(|| disc
                .pointer("/_meta")
                .and_then(|meta| meta.get("io.modelcontextprotocol/serverInfo"))
                .and_then(|info| info.get("name")))
            .and_then(Value::as_str),
        Some("xpd"),
        "MCP serverInfo.name mismatch: {disc}"
    );
    let versions = disc
        .get("supportedVersions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        versions.iter().any(|v| v.as_str() == Some("2026-07-28")),
        "MCP supportedVersions missing 2026-07-28: {versions:?}"
    );
    let caps = disc.get("capabilities").cloned().unwrap_or(Value::Null);
    for key in ["tools", "resources", "prompts", "completions"] {
        assert!(
            caps.get(key).is_some(),
            "MCP capabilities missing {key:?}: {caps}"
        );
    }
    let exts = caps.get("extensions").cloned().unwrap_or(Value::Null);
    assert!(
        exts.get("io.modelcontextprotocol/tasks").is_some(),
        "MCP extensions missing 'io.modelcontextprotocol/tasks': {exts}"
    );
    assert!(
        exts.get("io.modelcontextprotocol/skills").is_none(),
        "MCP extensions must not advertise SEP-2640 skills: {exts}"
    );
    let instructions = disc
        .get("instructions")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        !instructions.trim().is_empty(),
        "MCP server/discover missing self-contained instructions"
    );
    for forbidden in ["skill://", "SKILL.md"] {
        assert!(
            !instructions.contains(forbidden),
            "MCP server instructions must not reference {forbidden:?}"
        );
    }
    for phrase in ["python", "similar_to", "write_vectors"] {
        assert!(
            instructions.contains(phrase),
            "MCP server instructions missing v11 capability {phrase:?}"
        );
    }
}

fn check_tools_list(client: &mut McpClient) -> std::collections::HashMap<String, Value> {
    let list_resp = client.call("tools/list", None);
    let list_res = list_resp.get("result").unwrap();
    assert_eq!(
        list_res.get("ttlMs").and_then(Value::as_u64),
        Some(3_600_000),
        "MCP tools/list must advertise ttlMs=3600000: {list_res}"
    );
    assert_eq!(
        list_res.get("cacheScope").and_then(Value::as_str),
        Some("public"),
        "MCP tools/list must advertise cacheScope='public': {list_res}"
    );
    let mut tool_map = std::collections::HashMap::new();
    for tool in list_res
        .get("tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        tool_map.insert(
            tool.get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            tool,
        );
    }
    let tools: BTreeSet<&str> = tool_map.keys().map(String::as_str).collect();
    let expected: BTreeSet<&str> = EXPECTED_MCP_TOOLS.iter().copied().collect();
    assert_eq!(tools, expected, "MCP tools/list mismatch");
    let cli_out = Command::new(XPD).arg("commands").output().unwrap();
    assert!(cli_out.status.success(), "xpd commands failed: {cli_out:?}");
    let cli_raw: Value = serde_json::from_slice(&cli_out.stdout).unwrap();
    let mut cli_subcommands = BTreeSet::new();
    for entry in cli_raw.as_array().cloned().unwrap_or_default() {
        if let Some(name) = entry.get("name").and_then(Value::as_str) {
            if let Some(stripped) = name.strip_prefix("xpd ") {
                cli_subcommands.insert(stripped.to_owned());
            }
        }
    }
    let mut required = BTreeSet::new();
    for cmd in &cli_subcommands {
        if CLI_ONLY_COMMANDS.contains(&cmd.as_str()) {
            continue;
        }
        let mapped = match cmd.as_str() {
            "plan" => "fix_plan".to_owned(),
            "apply-plan" => "fix_apply_plan".to_owned(),
            other => other.replace('-', "_"),
        };
        required.insert(mapped);
    }
    let missing: Vec<&str> = required
        .iter()
        .map(String::as_str)
        .filter(|name| !tool_map.contains_key(*name))
        .collect();
    assert!(
        missing.is_empty(),
        "CLI-to-MCP parity drift, missing MCP tools: {missing:?}"
    );
    for (name, spec) in &tool_map {
        let in_schema = spec.get("inputSchema");
        assert!(
            in_schema.is_some() && spec.get("outputSchema").is_some(),
            "MCP tool `{name}` missing inputSchema or outputSchema"
        );
        let in_schema = in_schema.unwrap();
        assert!(
            in_schema.get("type").and_then(Value::as_str) == Some("object")
                && in_schema.get("title").is_none(),
            "MCP tool `{name}` inputSchema must be object without top-level title: {in_schema}"
        );
    }
    let find_desc = tool_map
        .get("find")
        .and_then(|tool| tool.get("description"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        find_desc.contains("code") && find_desc.contains("similar_to"),
        "MCP `find` description missing v11 code/similar_to guidance: {find_desc:?}"
    );
    let index_desc = tool_map
        .get("index")
        .and_then(|tool| tool.get("description"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        index_desc.contains("private") && index_desc.contains("code"),
        "MCP `index` description missing v11 private/code-vector guidance: {index_desc:?}"
    );
    for method in [
        "tools/list",
        "resources/list",
        "resources/templates/list",
        "prompts/list",
    ] {
        let bad = client.call(method, Some(json!({"cursor": "unexpected-cursor"})));
        assert_eq!(
            bad.pointer("/error/code").and_then(Value::as_i64),
            Some(-32602),
            "MCP `{method}` with unknown cursor must return -32602 InvalidParams: {bad}"
        );
    }
    for name in EDIT_MCP_TOOLS {
        let ann = tool_map
            .get(*name)
            .and_then(|tool| tool.get("annotations"))
            .cloned()
            .unwrap_or(Value::Null);
        for key in [
            "readOnlyHint",
            "openWorldHint",
            "destructiveHint",
            "idempotentHint",
        ] {
            assert_eq!(
                ann.get(key).and_then(Value::as_bool),
                Some(false),
                "MCP `{name}` annotations must match EDITS_FILES ({key}=false): {ann}"
            );
        }
    }
    for name in EXPECTED_MCP_TOOLS {
        if EDIT_MCP_TOOLS.contains(name) {
            continue;
        }
        let ann = tool_map
            .get(*name)
            .and_then(|tool| tool.get("annotations"))
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            ann.get("readOnlyHint").and_then(Value::as_bool),
            Some(true),
            "MCP `{name}` must set readOnlyHint=true: {ann}"
        );
    }
    tool_map
}

fn check_resources_and_prompts(client: &mut McpClient) {
    let res_resp = client.call("resources/list", None);
    let mut res_uris = BTreeSet::new();
    for resource in res_resp
        .pointer("/result/resources")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        if let Some(uri) = resource.get("uri").and_then(Value::as_str) {
            res_uris.insert(uri.to_owned());
        }
    }
    for req in ["xpd://version", "xpd://rules"] {
        assert!(res_uris.contains(req), "MCP resources/list missing {req:?}");
    }
    let skill_res: Vec<&str> = res_uris
        .iter()
        .map(String::as_str)
        .filter(|uri| uri.starts_with("skill://"))
        .collect();
    assert!(
        skill_res.is_empty(),
        "MCP resources/list must not expose skill:// URIs: {skill_res:?}"
    );
    let denied_skill = client.call(
        "resources/read",
        Some(json!({"uri": "skill://xpd/SKILL.md"})),
    );
    assert!(
        is_mcp_error(&denied_skill),
        "MCP resources/read unexpectedly served skill:// URI: {denied_skill}"
    );
    let tpl_resp = client.call("resources/templates/list", None);
    let mut tpl_uris = BTreeSet::new();
    for tpl in tpl_resp
        .pointer("/result/resourceTemplates")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        if let Some(uri) = tpl.get("uriTemplate").and_then(Value::as_str) {
            tpl_uris.insert(uri.to_owned());
        }
    }
    for req in ["xpd://rules/{package}", "xpd://rules/{package}/{rule}"] {
        assert!(
            tpl_uris.contains(req),
            "MCP resources/templates/list missing {req:?}"
        );
    }
    for read_uri in [
        "xpd://version",
        "xpd://rules",
        "xpd://rules/pandas",
        "xpd://rules/pandas/chained-assignment",
    ] {
        let resp = client.call("resources/read", Some(json!({"uri": read_uri})));
        let result = resp.get("result").cloned().unwrap_or(Value::Null);
        assert!(
            resp.get("error").is_none()
                && result
                    .get("contents")
                    .and_then(Value::as_array)
                    .is_some_and(|contents| !contents.is_empty()),
            "MCP resources/read `{read_uri}` failed: {resp}"
        );
        assert!(
            result.get("ttlMs").is_some() && result.get("cacheScope").is_some(),
            "MCP resources/read `{read_uri}` missing SEP-2549 cache hints"
        );
    }
    let unknown_rule = client.call(
        "resources/read",
        Some(json!({"uri": "xpd://rules/pandas/no-such-rule"})),
    );
    let unknown_message = unknown_rule
        .pointer("/error/message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        unknown_message.contains("uvx xpd@latest catalog"),
        "MCP unknown rule must point at `uvx xpd@latest catalog`: {unknown_rule}"
    );
    let prompts_resp = client.call("prompts/list", None);
    let prompt_list = prompts_resp
        .pointer("/result/prompts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let prompt_names: BTreeSet<&str> = prompt_list
        .iter()
        .filter_map(|prompt| prompt.get("name").and_then(Value::as_str))
        .collect();
    let expected_prompts: BTreeSet<&str> = EXPECTED_MCP_PROMPTS.iter().copied().collect();
    assert_eq!(prompt_names, expected_prompts, "MCP prompts/list mismatch");
    let refactor = prompt_list
        .iter()
        .find(|prompt| prompt.get("name").and_then(Value::as_str) == Some("refactor_data_logic"))
        .cloned()
        .unwrap_or(Value::Null);
    let refactor_desc = refactor
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        !refactor_desc.contains("uvx xpd@latest equiv"),
        "MCP prompt `refactor_data_logic` description should reference MCP `equiv`, not CLI launch: {refactor}"
    );
    for (name, args) in [
        ("lint_and_fix", json!({"path": "sample.py"})),
        (
            "review",
            json!({"target": "sample.py", "package": "pandas"}),
        ),
        (
            "refactor_data_logic",
            json!({"path": "sample.py", "goal": "replace loop"}),
        ),
        (
            "build_pipeline",
            json!({"data": "train.csv", "target": "y"}),
        ),
    ] {
        let resp = client.call(
            "prompts/get",
            Some(json!({"name": name, "arguments": args})),
        );
        let messages = resp
            .pointer("/result/messages")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert!(
            resp.get("error").is_none() && !messages.is_empty(),
            "MCP prompts/get `{name}` failed: {resp}"
        );
        let mut text = String::new();
        for message in &messages {
            if let Some(part) = message.pointer("/content/text").and_then(Value::as_str) {
                text.push_str(part);
                text.push(' ');
            }
        }
        for forbidden in ["skill://", "SKILL.md"] {
            assert!(
                !text.contains(forbidden),
                "MCP prompt `{name}` must not reference {forbidden:?}"
            );
        }
    }
    let comp_pkg = client.call(
        "completion/complete",
        Some(json!({
            "ref": {"type": "ref/resource", "uri": "xpd://rules/{package}"},
            "argument": {"name": "package", "value": "pan"}
        })),
    );
    let pkg_vals = comp_pkg
        .pointer("/result/completion/values")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        pkg_vals
            .iter()
            .any(|value| value.as_str() == Some("pandas")),
        "MCP completion for package 'pan' missing 'pandas': {pkg_vals:?}"
    );
    let comp_rule = client.call(
        "completion/complete",
        Some(json!({
            "ref": {"type": "ref/resource", "uri": "xpd://rules/{package}/{rule}"},
            "argument": {"name": "rule", "value": "chained"},
            "context": {"arguments": {"package": "pandas"}}
        })),
    );
    let rule_vals = comp_rule
        .pointer("/result/completion/values")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        rule_vals
            .iter()
            .any(|value| value.as_str() == Some("chained-assignment")),
        "MCP context-filtered completion for rule 'chained' missing 'chained-assignment': {rule_vals:?}"
    );
}

fn check_valid_calls(client: &mut McpClient, root: &Path) {
    write_file(
        &root.join("dirty_fix.py"),
        "import numpy as np\n\ndef f(x, y):\n    return np.alltrue(x) and bool(y)\n",
    );
    write_file(
        &root.join("local_mod.py"),
        "def greet(name: str = 'world') -> str:\n    return f'hi {name}'\n\ndef _helper(value: int) -> int:\n    return value + 1\n",
    );
    write_file(
        &root.join("facade/__init__.py"),
        "from .public import greet\n",
    );
    write_file(
        &root.join("facade/public.py"),
        "from .core import greet\n__all__ = ['greet']\n",
    );
    write_file(
        &root.join("facade/core.py"),
        "def greet(name): return name\n",
    );
    write_file(
        &root.join("facade/use.py"),
        "from facade import greet as hello\nhello(name='world')\n",
    );
    write_file(&root.join("eq_a.py"), "result = [1, 2, 3]\n");
    write_file(&root.join("eq_b.py"), "result = [1, 2, 3]\n");
    let valid_calls: Vec<(&str, Value)> = vec![
        ("check", json!({"paths": ["dirty_fix.py"]})),
        (
            "audit",
            json!({"paths": ["dirty_fix.py"], "strict_clean": true}),
        ),
        ("fix", json!({"paths": ["dirty_fix.py"]})),
        (
            "audit",
            json!({"paths": ["dirty_fix.py"], "strict_clean": true}),
        ),
        ("map", json!({"paths": ["."]})),
        ("index", json!({"target": "local_mod.py"})),
        ("index", json!({"target": "facade"})),
        (
            "discovery_gate",
            json!({
                "paths": ["facade"],
                "discovery": {
                    "question": {"task": "greet by name"},
                    "candidates": {"symbols": [{"name": "facade.greet", "kind": "symbol", "package": "facade"}]},
                    "choice": {"name": "facade.greet", "reason": "Public export", "symbols": ["facade.greet"]}
                }
            }),
        ),
        ("find", json!({"query": "merge dataframes"})),
        (
            "find",
            json!({"query": "pandas.DataFrame.merge", "exact": true}),
        ),
        ("find", json!({"role": "splitters", "limit": 3})),
        (
            "catalog",
            json!({"rules": ["pandas/chained-assignment"], "include_doc": true}),
        ),
        ("equiv", json!({"scripts": ["eq_a.py", "eq_b.py"]})),
        ("fix_plan", json!({"paths": ["sample.py"]})),
        (
            "fix_apply_plan",
            json!({"answers": [], "paths": ["sample.py"]}),
        ),
        (
            "discovery_gate",
            json!({
                "paths": ["sample.py"],
                "discovery": {
                    "question": {"task": "build dataframe"},
                    "candidates": {"symbols": [{
                        "name": "pandas.DataFrame", "kind": "symbol", "package": "pandas",
                        "callable": "class", "parameters": ["data"],
                        "summary": "Two-dimensional table.", "members": [], "rules": []
                    }]},
                    "choice": {"name": "pandas.DataFrame", "reason": "Direct table construction.", "symbols": ["pandas.DataFrame"]}
                }
            }),
        ),
    ];
    let mut audit_seen = 0;
    let mut timings: Vec<String> = Vec::new();
    for (tool_name, arguments) in &valid_calls {
        let started = Instant::now();
        let resp = tool_call_timeout(client, tool_name, arguments);
        timings.push(format!(
            "{tool_name} {:.1}s",
            started.elapsed().as_secs_f64()
        ));
        assert!(
            !is_mcp_error(&resp),
            "MCP valid call `{tool_name}` failed: {resp}"
        );
        let sc = resp
            .pointer("/result/structuredContent")
            .cloned()
            .unwrap_or(Value::Null);
        assert!(
            !sc.is_null(),
            "MCP valid call `{tool_name}` missing structuredContent: {resp}"
        );
        match *tool_name {
            "check" => assert!(
                sc.get("issues")
                    .and_then(Value::as_array)
                    .is_some_and(|issues| !issues.is_empty()),
                "MCP check expected diagnostics on dirty_fix.py, got {sc}"
            ),
            "fix" => assert!(
                sc.get("fixed").and_then(Value::as_u64).unwrap_or(0) >= 1,
                "MCP fix expected >=1 fixed issue on dirty_fix.py, got {sc}"
            ),
            "audit" => {
                audit_seen += 1;
                if audit_seen == 1 {
                    let next = sc.get("next").cloned().unwrap_or(Value::Null);
                    assert!(
                        sc.get("strict_clean").and_then(Value::as_bool) == Some(false)
                            && matches!(
                                next.get("tool").and_then(Value::as_str),
                                Some("check" | "fix_plan")
                            ),
                        "MCP dirty audit missing MCP next.tool guidance: {sc}"
                    );
                    assert!(
                        next.get("command")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .starts_with("uvx xpd@latest "),
                        "MCP audit next.command must launch uvx xpd@latest: {next}"
                    );
                } else {
                    assert!(
                        sc.get("strict_clean").and_then(Value::as_bool) == Some(true)
                            && sc.get("next").is_some_and(Value::is_null),
                        "MCP clean audit expected strict_clean=true, next=null: {sc}"
                    );
                }
            }
            "map" => assert!(
                sc.get("total_files").and_then(Value::as_u64).unwrap_or(0) >= 1,
                "MCP map expected >=1 Python file, got {sc}"
            ),
            "index" => {
                if arguments.get("target").and_then(Value::as_str) == Some("local_mod.py") {
                    assert_eq!(
                        sc.get("entries").and_then(Value::as_u64),
                        Some(2),
                        "MCP index expected 2 entries for local_mod.py, got {sc}"
                    );
                }
            }
            "find" => {
                if arguments.get("exact").and_then(Value::as_bool) == Some(true) {
                    assert_eq!(
                        sc.pointer("/entry/name").and_then(Value::as_str),
                        Some("pandas.DataFrame.merge"),
                        "MCP find exact mismatch: {sc}"
                    );
                }
            }
            "catalog" => assert!(
                sc.get("total").and_then(Value::as_u64) == Some(1)
                    && sc
                        .pointer("/rules/0/doc")
                        .and_then(Value::as_str)
                        .is_some_and(|doc| !doc.is_empty()),
                "MCP catalog include_doc mismatch: {sc}"
            ),
            "equiv" => assert!(
                sc.get("equivalent").is_some(),
                "MCP equiv missing `equivalent` field: {sc}"
            ),
            "discovery_gate" => assert_eq!(
                sc.pointer("/gate/passed").and_then(Value::as_bool),
                Some(true),
                "MCP discovery_gate expected passed=true, got {sc}"
            ),
            _ => {}
        }
    }
    eprintln!(
        "protocol surfaces: MCP tools/call timings: {}",
        timings.join(", ")
    );
    for (tool_name, arguments) in [
        ("check", json!({"paths": ["../escape.py"]})),
        ("fix", json!({"paths": ["../escape.py"]})),
        ("audit", json!({"paths": ["../escape.py"]})),
        ("map", json!({"paths": ["../escape.py"]})),
        ("index", json!({"target": "../escape.py"})),
        ("equiv", json!({"scripts": ["../escape.py", "eq_b.py"]})),
    ] {
        let resp = tool_call(client, tool_name, &arguments);
        assert!(
            is_mcp_error(&resp),
            "MCP `{tool_name}` unexpectedly allowed path outside root: {resp}"
        );
    }
    let bad_disc = tool_call(
        client,
        "discovery_gate",
        &json!({
            "paths": ["sample.py"],
            "discovery": {
                "question": {"task": "read csv"},
                "candidates": {"symbols": [{
                    "name": "pandas.read_csv", "kind": "symbol", "package": "pandas",
                    "callable": "function", "parameters": ["filepath_or_buffer"],
                    "summary": "Read CSV.", "members": [], "rules": []
                }]},
                "choice": {"name": "pandas.read_csv", "reason": "Load CSV.", "symbols": ["pandas.read_csv"]}
            }
        }),
    );
    assert!(
        !is_mcp_error(&bad_disc),
        "MCP failing discovery_gate returned error instead of proof: {bad_disc}"
    );
    assert_eq!(
        bad_disc
            .pointer("/result/structuredContent/gate/passed")
            .and_then(Value::as_bool),
        Some(false),
        "MCP discovery_gate expected passed=false for uncalled symbol: {bad_disc}"
    );
    let task_resp = tool_call(
        client,
        "fix_plan",
        &json!({"paths": ["sample.py"], "background": true}),
    );
    let task_res = task_resp.get("result").cloned().unwrap_or(Value::Null);
    let task_id = task_res
        .get("taskId")
        .and_then(Value::as_str)
        .or_else(|| task_res.pointer("/task/taskId").and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned();
    assert!(
        task_res.get("resultType").and_then(Value::as_str) == Some("task") && !task_id.is_empty(),
        "MCP SEP-2663 background fix_plan did not return task: {task_resp}"
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut final_status: Option<String> = None;
    while Instant::now() < deadline {
        let resp = client.call_timeout(
            "tasks/get",
            Some(json!({"taskId": task_id})),
            Duration::from_secs(10),
        );
        let result = resp.get("result").cloned().unwrap_or(Value::Null);
        let state = result.get("task").cloned().unwrap_or(result);
        let status = state
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if ["completed", "failed", "cancelled"].contains(&status.as_str()) {
            final_status = Some(status);
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        final_status.as_deref(),
        Some("completed"),
        "MCP SEP-2663 task did not complete: {final_status:?}"
    );
    let public_only = tool_call(
        client,
        "index",
        &json!({"target": "local_mod.py", "include_private": false}),
    );
    assert!(
        !is_mcp_error(&public_only)
            && public_only
                .pointer("/result/structuredContent/entries")
                .and_then(Value::as_u64)
                == Some(1),
        "MCP index include_private=false expected 1 public entry, got {public_only}"
    );
    let missing_vecs = tool_call(client, "find", &json!({"code": "def f(x): return x + 1"}));
    assert!(
        is_mcp_error(&missing_vecs)
            && mcp_error_text(&missing_vecs).contains("uvx xpd@latest index"),
        "MCP find(code=...) without code vectors must guide to `uvx xpd@latest index`: {missing_vecs}"
    );
    let find_task = tool_call(
        client,
        "find",
        &json!({"role": "splitters", "limit": 2, "background": true}),
    );
    let find_task_res = find_task.get("result").cloned().unwrap_or(Value::Null);
    let find_task_id = find_task_res
        .get("taskId")
        .and_then(Value::as_str)
        .or_else(|| {
            find_task_res
                .pointer("/task/taskId")
                .and_then(Value::as_str)
        })
        .unwrap_or_default();
    assert!(
        find_task_res.get("resultType").and_then(Value::as_str) == Some("task")
            && !find_task_id.is_empty(),
        "MCP SEP-2663 background find did not return task: {find_task}"
    );
    for (tool_name, arguments) in [
        ("fix_apply_plan", json!({"paths": ["sample.py"]})),
        ("discovery_gate", json!({"paths": ["sample.py"]})),
        (
            "find",
            json!({"code": "def f(): return 1", "role": "splitters"}),
        ),
        (
            "find",
            json!({"similar_to": "local_mod.greet", "kind": "symbol"}),
        ),
        (
            "find",
            json!({"code": "def f(): return 1", "category": "data"}),
        ),
        (
            "find",
            json!({"query": "pandas.DataFrame", "exact": true, "package": "pandas"}),
        ),
    ] {
        let resp = tool_call(client, tool_name, &arguments);
        assert!(
            is_mcp_error(&resp),
            "MCP malformed call `{tool_name}` unexpectedly succeeded: {resp}"
        );
        assert!(
            mcp_error_text(&resp)
                .to_lowercase()
                .contains("validation error"),
            "MCP malformed call `{tool_name}` error lacked `validation error`: {:?}",
            mcp_error_text(&resp)
        );
    }
}

#[test]
fn mcp_stdio() {
    let dir = sample_root();
    let mut client = McpClient::stdio(dir.path());
    check_discover(&mut client);
    check_tools_list(&mut client);
    check_resources_and_prompts(&mut client);
    check_valid_calls(&mut client, dir.path());
    client.close();
}

#[test]
fn mcp_legacy_compat() {
    let dir = sample_root();
    let mut client = McpClient::stdio(dir.path());
    let init = client.call_no_meta(
        "initialize",
        Some(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": {"name": "xpd-legacy-gate", "version": "1.0"}
        })),
    );
    assert_eq!(
        init.pointer("/result/protocolVersion")
            .and_then(Value::as_str),
        Some("2024-11-05"),
        "MCP legacy 2024-11-05 negotiate failed: {init}"
    );
    client.notify("notifications/initialized");
    let list = client.call_no_meta("tools/list", Some(json!({})));
    let tool_values = list
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let tools: BTreeSet<&str> = tool_values
        .iter()
        .filter_map(|tool| tool.get("name").and_then(Value::as_str))
        .collect();
    let expected: BTreeSet<&str> = EXPECTED_MCP_TOOLS.iter().copied().collect();
    assert_eq!(tools, expected, "MCP legacy tools/list mismatch");
    client.close();
}

#[test]
fn mcp_mrtr_roots() {
    let dir = sample_root();
    let root = dir.path().to_path_buf();
    let mut client = McpClient::spawn(&["mcp".to_owned()], &root, &|cmd: &mut Command| {
        cmd.env_remove("XPD_MCP_ROOT")
            .env("XPD_MCP_USE_CLIENT_ROOTS", "1");
    });
    let first = tool_call(&mut client, "fix_plan", &json!({"paths": ["sample.py"]}));
    let result = first.get("result").cloned().unwrap_or(Value::Null);
    assert!(
        result.get("resultType").and_then(Value::as_str) == Some("input_required")
            && result
                .get("inputRequests")
                .and_then(Value::as_object)
                .is_some_and(|req| req.contains_key("project_roots")),
        "MCP MRTR roots expected input_required, got: {first}"
    );
    let second = client.call(
        "tools/call",
        Some(json!({
            "name": "fix_plan",
            "arguments": {"paths": ["sample.py"]},
            "inputResponses": {"project_roots": {"roots": [{"uri": file_uri(&root)}]}}
        })),
    );
    assert!(
        !is_mcp_error(&second) && second.pointer("/result/structuredContent").is_some(),
        "MCP MRTR roots resume failed: {second}"
    );
    client.close();
}

#[test]
fn mcp_catalog_mtime() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write_file(&root.join("sgconfig.yml"), "ruleDirs:\n  - local-rules\n");
    let rule_file = root.join("local-rules/custom-check.yml");
    write_file(
        &rule_file,
        "id: custom-check\nlanguage: Python\nseverity: warning\nmessage: mtime-v1\nrule:\n  pattern: foo()\n",
    );
    let mut client = McpClient::stdio(root);
    let first = client.call("resources/read", Some(json!({"uri": "xpd://rules"})));
    let first_text = first
        .pointer("/result/contents/0/text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        first_text.contains("mtime-v1"),
        "MCP catalog missing local rule message mtime-v1"
    );
    write_file(
        &rule_file,
        "id: custom-check\nlanguage: Python\nseverity: warning\nmessage: mtime-v2-updated\nrule:\n  pattern: foo()\n",
    );
    let second = client.call("resources/read", Some(json!({"uri": "xpd://rules"})));
    let second_text = second
        .pointer("/result/contents/0/text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        second_text.contains("mtime-v2-updated"),
        "MCP catalog did not invalidate cache after local rule edit"
    );
    client.close();
}

fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn decode_chunked(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = body;
    loop {
        let Some(nl) = rest.windows(2).position(|pair| pair == b"\r\n") else {
            return out;
        };
        let size_text = String::from_utf8_lossy(&rest[..nl])
            .trim()
            .split(';')
            .next()
            .unwrap_or("0")
            .to_owned();
        let Ok(size) = usize::from_str_radix(&size_text, 16) else {
            return out;
        };
        if size == 0 {
            return out;
        }
        let start = nl + 2;
        if rest.len() < start + size {
            return out;
        }
        out.extend_from_slice(&rest[start..start + size]);
        rest = &rest[start + size..];
        if rest.starts_with(b"\r\n") {
            rest = &rest[2..];
        }
    }
}

fn http_post(port: u16, payload: &str, headers: &[(&str, String)]) -> (u16, String) {
    let (status, _, body) = http_exchange(port, payload, headers);
    (status, body)
}

fn http_exchange(port: u16, payload: &str, headers: &[(&str, String)]) -> (u16, String, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut request = format!(
        "POST /mcp HTTP/1.1\r\nContent-Length: {}\r\nConnection: close\r\n",
        payload.len()
    );
    let mut has_host = false;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("host") {
            has_host = true;
        }
        write!(request, "{name}: {value}\r\n").unwrap();
    }
    if !has_host {
        write!(request, "Host: 127.0.0.1:{port}\r\n").unwrap();
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    stream.write_all(payload.as_bytes()).unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let split = raw
        .windows(4)
        .position(|pair| pair == b"\r\n\r\n")
        .expect("HTTP response missing header terminator");
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let status: u16 = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let mut body = raw[split + 4..].to_vec();
    if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        body = decode_chunked(&body);
    }
    (status, head, String::from_utf8_lossy(&body).to_string())
}

fn start_mcp_http(root: &Path, host: &str, port: u16, configure: &dyn Fn(&mut Command)) -> Child {
    let mut cmd = Command::new(XPD);
    cmd.args([
        "mcp",
        "--root",
        &root.display().to_string(),
        "--transport",
        "http",
        "--host",
        host,
        "--port",
        &port.to_string(),
    ])
    .current_dir(root)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    configure(&mut cmd);
    let mut child = cmd.spawn().unwrap();
    let connect_host = if host == "0.0.0.0" { "127.0.0.1" } else { host };
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if child.try_wait().unwrap().is_some() {
            let _ = child.wait();
            panic!("MCP HTTP server ({host}) exited early");
        }
        if TcpStream::connect((connect_host, port)).is_ok() {
            return child;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    child.kill().unwrap();
    let _ = child.wait();
    panic!("MCP HTTP server ({host}) failed to bind within 5s");
}

fn stop_proc(mut child: Child) {
    child.kill().unwrap();
    let _ = child.wait();
}

enum RunOutcome {
    Exited { code: i32, stderr: String },
    TimedOut { stderr: String },
}

fn run_with_timeout(mut cmd: Command, timeout: Duration) -> RunOutcome {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr_pipe = child.stderr.take().unwrap();
    let code = wait_child(child, timeout);
    let mut stderr = String::new();
    let _ = stderr_pipe.read_to_string(&mut stderr);
    match code {
        Some(code) => RunOutcome::Exited { code, stderr },
        None => RunOutcome::TimedOut { stderr },
    }
}

fn http_command(root: &Path, host: &str, configure: &dyn Fn(&mut Command)) -> Command {
    let mut cmd = Command::new(XPD);
    cmd.args([
        "mcp",
        "--root",
        &root.display().to_string(),
        "--transport",
        "http",
        "--host",
        host,
        "--port",
        "0",
    ])
    .current_dir(root);
    configure(&mut cmd);
    cmd
}

#[test]
fn mcp_http() {
    let dir = sample_root();
    let root = dir.path().to_path_buf();
    let denied = run_with_timeout(
        http_command(&root, "198.51.100.1", &|cmd: &mut Command| {
            clean_env(cmd);
        }),
        Duration::from_secs(10),
    );
    match denied {
        RunOutcome::Exited { code: 0, stderr } => panic!(
            "MCP HTTP on non-loopback 198.51.100.1 without XPD_MCP_AUTH_TOKEN unexpectedly succeeded: {stderr}"
        ),
        RunOutcome::TimedOut { stderr } => panic!(
            "MCP HTTP on non-loopback 198.51.100.1 without XPD_MCP_AUTH_TOKEN timed out instead of refusing: {stderr}"
        ),
        RunOutcome::Exited { stderr, .. } => {
            assert!(
                stderr.contains("XPD_MCP_AUTH_TOKEN")
                    && stderr.contains(
                        "HTTP transport on non-loopback host '198.51.100.1' requires an authentication token"
                    ),
                "MCP HTTP on non-loopback 198.51.100.1 failed for the wrong reason (expected auth-token refusal): {stderr}"
            );
        }
    }
    let widened = run_with_timeout(
        http_command(&root, "127.0.0.1", &|cmd: &mut Command| {
            clean_env(cmd);
            cmd.env("XPD_MCP_ALLOWED_HOSTS", "remote.example");
        }),
        Duration::from_secs(2),
    );
    match widened {
        RunOutcome::Exited { code: 0, stderr } => panic!(
            "MCP HTTP with non-loopback XPD_MCP_ALLOWED_HOSTS without XPD_MCP_AUTH_TOKEN unexpectedly succeeded: {stderr}"
        ),
        RunOutcome::TimedOut { stderr } => panic!(
            "MCP HTTP with non-loopback XPD_MCP_ALLOWED_HOSTS without XPD_MCP_AUTH_TOKEN bound instead of refusing: {stderr}"
        ),
        RunOutcome::Exited { stderr, .. } => {
            assert!(
                stderr.contains("XPD_MCP_AUTH_TOKEN")
                    && stderr.contains(
                        "non-loopback allowed host 'remote.example' requires an authentication token"
                    ),
                "MCP HTTP with non-loopback XPD_MCP_ALLOWED_HOSTS failed for the wrong reason (expected auth-token refusal): {stderr}"
            );
        }
    }
    let (payload, base_headers) = discover_2026_request();
    let loopback_port = free_port();
    let loopback_proc = start_mcp_http(&root, "127.0.0.1", loopback_port, &clean_env);
    let (code, body) = http_post(loopback_port, &payload, &base_headers);
    assert!(
        code == 200 && body.contains("\"2026-07-28\""),
        "MCP HTTP loopback no-token valid request returned {code}: {body}"
    );
    let mut spoofed = base_headers.clone();
    spoofed.push(("Host", "evil.example".to_owned()));
    let (code, _) = http_post(loopback_port, &payload, &spoofed);
    assert_eq!(code, 403, "MCP HTTP loopback spoofed Host must return 403");
    let mut foreign = base_headers.clone();
    foreign.push(("Origin", "https://evil.example".to_owned()));
    let (code, _) = http_post(loopback_port, &payload, &foreign);
    assert_eq!(
        code, 403,
        "MCP HTTP loopback foreign Origin must return 403"
    );
    let mut null_origin = base_headers.clone();
    null_origin.push(("Origin", "null".to_owned()));
    let (code, _) = http_post(loopback_port, &payload, &null_origin);
    assert_eq!(code, 403, "MCP HTTP loopback null Origin must return 403");
    stop_proc(loopback_proc);
    let port = free_port();
    let auth_value = format!(
        "{:x}{:x}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        std::process::id()
    );
    let proc = start_mcp_http(&root, "0.0.0.0", port, &|cmd: &mut Command| {
        clean_env(cmd);
        cmd.env("XPD_MCP_AUTH_TOKEN", &auth_value)
            .env("XPD_MCP_ALLOWED_HOSTS", "remote.example")
            .env("XPD_MCP_ALLOWED_ORIGINS", "https://trusted.example:443");
    });
    let mut auth_headers = base_headers.clone();
    auth_headers.push(("Authorization", format!("Bearer {auth_value}")));
    let (code, _) = http_post(port, &payload, &base_headers);
    assert_eq!(code, 401, "MCP HTTP unauthorized POST must return 401");
    let (code, body) = http_post(port, &payload, &auth_headers);
    assert!(
        code == 200 && body.contains("\"2026-07-28\"") && body.contains("\"xpd\""),
        "MCP HTTP authorized loopback POST returned {code}: {body}"
    );
    let mut remote_host = auth_headers.clone();
    remote_host.push(("Host", format!("remote.example:{port}")));
    let (code, body) = http_post(port, &payload, &remote_host);
    assert!(
        code == 200 && body.contains("\"2026-07-28\""),
        "MCP HTTP wildcard+token allowed non-loopback Host returned {code}, expected 200: {body}"
    );
    let mut evil_host = auth_headers.clone();
    evil_host.push(("Host", "evil.example".to_owned()));
    let (code, _) = http_post(port, &payload, &evil_host);
    assert_eq!(
        code, 403,
        "MCP HTTP wildcard+token spoofed Host must return 403"
    );
    let mut evil_origin = auth_headers.clone();
    evil_origin.push(("Origin", "https://evil.example".to_owned()));
    let (code, _) = http_post(port, &payload, &evil_origin);
    assert_eq!(
        code, 403,
        "MCP HTTP wildcard+token foreign Origin must return 403"
    );
    let mut trusted = auth_headers.clone();
    trusted.push(("Host", format!("remote.example:{port}")));
    trusted.push(("Origin", "https://trusted.example".to_owned()));
    let (code, body) = http_post(port, &payload, &trusted);
    assert!(
        code == 200 && body.contains("\"2026-07-28\""),
        "MCP HTTP wildcard+token allowed Origin returned {code}, expected 200: {body}"
    );
    stop_proc(proc);
}

#[test]
fn mcp_2026_results_are_complete() {
    let dir = sample_root();
    let mut client = McpClient::stdio(dir.path());
    for (method, params) in [
        ("server/discover", None),
        ("tools/list", None),
        ("resources/list", None),
        ("resources/templates/list", None),
        ("prompts/list", None),
        (
            "tools/call",
            Some(json!({"name": "catalog", "arguments": {"rules": ["pandas"]}})),
        ),
        ("resources/read", Some(json!({"uri": "xpd://rules"}))),
        (
            "prompts/get",
            Some(json!({"name": "review", "arguments": {"target": "sample.py"}})),
        ),
        (
            "completion/complete",
            Some(json!({
                "ref": {"type": "ref/prompt", "name": "review"},
                "argument": {"name": "target", "value": "sam"}
            })),
        ),
    ] {
        let resp = client.call(method, params);
        assert_eq!(
            resp.pointer("/result/resultType").and_then(Value::as_str),
            Some("complete"),
            "MCP 2026-07-28 {method} must return resultType=complete: {resp}"
        );
    }
    client.close();
}

#[test]
fn mcp_2026_discover_has_cache_hints() {
    let dir = sample_root();
    let mut client = McpClient::stdio(dir.path());
    let resp = client.call("server/discover", None);
    assert!(
        resp.pointer("/result/ttlMs").is_some_and(Value::is_u64),
        "MCP server/discover must carry ttlMs: {resp}"
    );
    assert!(
        matches!(
            resp.pointer("/result/cacheScope").and_then(Value::as_str),
            Some("public" | "private")
        ),
        "MCP server/discover must carry cacheScope: {resp}"
    );
    client.close();
}

#[test]
fn mcp_tool_argument_errors_are_tool_results() {
    let dir = sample_root();
    let mut client = McpClient::stdio(dir.path());
    for (tool_name, arguments, expected) in [
        (
            "find",
            json!({"query": "merge dataframes", "code": "def f(): return 1"}),
            "at most one of `query`, `code`",
        ),
        ("find", json!({"role": "no-such-role"}), "unknown role"),
        ("find", json!({}), "provide `query`"),
        ("fix_plan", json!({"paths": 123}), "invalid type"),
        ("fix_apply_plan", json!({}), "missing field `answers`"),
        (
            "index",
            json!({"target": " "}),
            "`target` must not be empty",
        ),
        ("equiv", json!({"scripts": []}), "`scripts` must contain"),
        (
            "discovery_gate",
            json!({
                "paths": ["sample.py"],
                "discovery": {
                    "question": {"task": ""},
                    "candidates": {},
                    "choice": {"name": "a.b", "reason": "r", "symbols": ["a.b"]}
                }
            }),
            "discovery.question.task must not be empty",
        ),
    ] {
        let resp = tool_call(&mut client, tool_name, &arguments);
        assert_eq!(
            resp.pointer("/result/isError").and_then(Value::as_bool),
            Some(true),
            "MCP SEP-1303 `{tool_name}` {arguments} must return an isError tool result: {resp}"
        );
        assert_eq!(
            resp.pointer("/result/resultType").and_then(Value::as_str),
            Some("complete"),
            "MCP SEP-1303 `{tool_name}` result must be complete: {resp}"
        );
        let text = mcp_error_text(&resp);
        assert!(
            text.contains("validation error") && text.contains(expected),
            "MCP SEP-1303 `{tool_name}` error must explain {expected:?}: {text:?}"
        );
    }
    client.close();
}

#[test]
fn mcp_unknown_tool_is_method_not_found() {
    let dir = sample_root();
    let mut client = McpClient::stdio(dir.path());
    let resp = tool_call(&mut client, "xpd_unknown_tool", &json!({}));
    assert_eq!(
        resp.pointer("/error/code").and_then(Value::as_i64),
        Some(-32601),
        "MCP unknown tool must stay a JSON-RPC method-not-found error: {resp}"
    );
    assert!(
        mcp_error_text(&resp)
            .to_lowercase()
            .contains("unknown tool"),
        "MCP unknown tool error lacked 'unknown tool': {:?}",
        mcp_error_text(&resp)
    );
    client.close();
}

fn discover_2026_request() -> (String, Vec<(&'static str, String)>) {
    let payload = json!({
        "jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": {"_meta": meta_2026()}
    })
    .to_string();
    let headers = vec![
        ("Content-Type", "application/json".to_owned()),
        ("Accept", "application/json, text/event-stream".to_owned()),
        ("MCP-Protocol-Version", "2026-07-28".to_owned()),
        ("Mcp-Method", "server/discover".to_owned()),
    ];
    (payload, headers)
}

#[test]
fn mcp_http_2026_post_has_no_session() {
    let dir = sample_root();
    let port = free_port();
    let proc = start_mcp_http(dir.path(), "127.0.0.1", port, &clean_env);
    let (payload, headers) = discover_2026_request();
    let (code, head, body) = http_exchange(port, &payload, &headers);
    stop_proc(proc);
    assert_eq!(code, 200, "MCP HTTP 2026-07-28 POST failed: {body}");
    assert!(
        !head.to_ascii_lowercase().contains("mcp-session-id"),
        "MCP HTTP 2026-07-28 POST must not create a session: {head}"
    );
}

#[test]
fn mcp_http_duplicate_protocol_version_is_rejected() {
    let dir = sample_root();
    let port = free_port();
    let proc = start_mcp_http(dir.path(), "127.0.0.1", port, &clean_env);
    let (payload, mut headers) = discover_2026_request();
    headers.push(("MCP-Protocol-Version", "2026-07-28".to_owned()));
    let (code, body) = http_post(port, &payload, &headers);
    stop_proc(proc);
    assert_eq!(
        code, 400,
        "MCP HTTP duplicate MCP-Protocol-Version must return 400: {body}"
    );
}

#[test]
fn mcp_http_2026_requires_protocol_metadata() {
    let dir = sample_root();
    let port = free_port();
    let proc = start_mcp_http(dir.path(), "127.0.0.1", port, &clean_env);
    let list = |params: Value| {
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": params}).to_string()
    };
    let base = vec![
        ("Content-Type", "application/json".to_owned()),
        ("Accept", "application/json, text/event-stream".to_owned()),
        ("Mcp-Method", "tools/list".to_owned()),
    ];
    let mut versioned = base.clone();
    versioned.push(("MCP-Protocol-Version", "2026-07-28".to_owned()));
    let no_meta = http_post(port, &list(json!({})), &versioned);
    let no_header = http_post(port, &list(json!({"_meta": meta_2026()})), &base);
    stop_proc(proc);
    assert_eq!(
        no_meta.0, 400,
        "MCP HTTP 2026-07-28 request without _meta must return 400: {}",
        no_meta.1
    );
    assert_eq!(
        no_header.0, 400,
        "MCP HTTP 2026-07-28 request without MCP-Protocol-Version must return 400: {}",
        no_header.1
    );
}

#[test]
fn mcp_http_legacy_client_keeps_session() {
    let dir = sample_root();
    let port = free_port();
    let proc = start_mcp_http(dir.path(), "127.0.0.1", port, &clean_env);
    let base = vec![
        ("Content-Type", "application/json".to_owned()),
        ("Accept", "application/json, text/event-stream".to_owned()),
    ];
    let init = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "xpd-legacy-http-gate", "version": "1.0"}
        }
    })
    .to_string();
    let (init_code, init_head, init_body) = http_exchange(port, &init, &base);
    let session = init_head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("mcp-session-id"))
        .map(|(_, value)| value.trim().to_owned());
    let mut in_session = base.clone();
    in_session.push(("Mcp-Session-Id", session.clone().unwrap_or_default()));
    let (ready_code, _) = http_post(
        port,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
        &in_session,
    );
    let (list_code, list_body) = http_post(
        port,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}).to_string(),
        &in_session,
    );
    stop_proc(proc);
    assert!(
        init_code == 200 && session.is_some(),
        "MCP HTTP 2025-11-25 initialize must open a session, got {init_code}: {init_head} {init_body}"
    );
    assert_eq!(ready_code, 202, "MCP HTTP legacy initialized failed");
    assert!(
        list_code == 200 && list_body.contains("discovery_gate"),
        "MCP HTTP legacy tools/list returned {list_code}: {list_body}"
    );
    assert!(
        !list_body.contains("resultType"),
        "MCP HTTP legacy tools/list must keep the wire shape without resultType"
    );
}

fn subscription_id(msg: &Value) -> Option<u64> {
    msg.get("params")?
        .get("_meta")?
        .get("io.modelcontextprotocol/subscriptionId")?
        .as_u64()
}

fn method_of(msg: &Value) -> Option<&str> {
    msg.get("method").and_then(Value::as_str)
}

fn rule_yaml(id: &str, message: &str) -> String {
    format!(
        "id: {id}\nlanguage: Python\nseverity: warning\nmessage: {message}\nrule:\n  pattern: foo()\n"
    )
}

/// Moves complete contents into place, so that the server sees each change exactly once. Edits in
/// quick succession need different lengths, because file times advance only every few milliseconds.
fn swap_file(root: &Path, relative: &str, text: &str) {
    let staged = root.join("staged.tmp");
    write_file(&staged, text);
    fs::rename(&staged, root.join(relative)).unwrap();
}

fn rules_root() -> TempDir {
    let dir = TempDir::new().unwrap();
    write_file(
        &dir.path().join("sgconfig.yml"),
        "ruleDirs:\n  - local-rules\n",
    );
    write_file(
        &dir.path().join("local-rules/custom-check.yml"),
        &rule_yaml("custom-check", "v1"),
    );
    dir
}

fn assert_acknowledged(msg: &Value, listen_id: u64, accepted: &Value) {
    assert_eq!(
        method_of(msg),
        Some("notifications/subscriptions/acknowledged"),
        "MCP subscriptions/listen must first acknowledge the subscription: {msg}"
    );
    assert_eq!(
        subscription_id(msg),
        Some(listen_id),
        "MCP acknowledgment must carry the listen request ID: {msg}"
    );
    assert_eq!(
        msg.pointer("/params/notifications"),
        Some(accepted),
        "MCP acknowledgment must echo the accepted filter: {msg}"
    );
}

fn assert_catalog_change(messages: &[Value; 2], listen_id: u64, change: &str) {
    let [listed, updated] = messages;
    assert_eq!(
        method_of(listed),
        Some("notifications/resources/list_changed"),
        "MCP subscription must report the resource list after {change}: {listed}"
    );
    assert_eq!(
        method_of(updated),
        Some("notifications/resources/updated"),
        "MCP subscription must report the resource after {change}: {updated}"
    );
    assert_eq!(
        updated.pointer("/params/uri").and_then(Value::as_str),
        Some("xpd://rules"),
        "MCP subscription must name the changed resource after {change}: {updated}"
    );
    for msg in messages {
        assert_eq!(
            subscription_id(msg),
            Some(listen_id),
            "MCP notification after {change} must carry the listen request ID: {msg}"
        );
    }
}

#[test]
fn mcp_subscription_capabilities_are_advertised() {
    let dir = rules_root();
    let mut client = McpClient::stdio(dir.path());
    let resp = client.call("server/discover", None);
    assert_eq!(
        resp.pointer("/result/capabilities/resources"),
        Some(&json!({"listChanged": true, "subscribe": true})),
        "MCP server/discover must advertise resource subscriptions: {resp}"
    );
    client.close();
}

#[test]
fn mcp_legacy_client_is_not_offered_subscriptions() {
    let dir = rules_root();
    let mut client = McpClient::stdio(dir.path());
    let init = client.call_no_meta(
        "initialize",
        Some(json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "xpd-legacy-gate", "version": "1.0"}
        })),
    );
    client.notify("notifications/initialized");
    let subscribe = client.call_no_meta("resources/subscribe", Some(json!({"uri": "xpd://rules"})));
    assert_eq!(
        init.pointer("/result/capabilities/resources"),
        Some(&json!({})),
        "MCP 2025-11-25 initialize must not advertise subscriptions: {init}"
    );
    assert_eq!(
        subscribe.pointer("/error/code").and_then(Value::as_i64),
        Some(-32601),
        "MCP 2025-11-25 resources/subscribe is not served: {subscribe}"
    );
    client.close();
}

#[test]
fn mcp_subscription_needs_a_fixed_root() {
    let dir = rules_root();
    let mut client = McpClient::spawn(&["mcp".to_owned()], dir.path(), &|cmd: &mut Command| {
        clean_env(cmd);
        cmd.env("XPD_MCP_USE_CLIENT_ROOTS", "1");
    });
    let discover = client.call("server/discover", None);
    let listen = client.call(
        "subscriptions/listen",
        Some(json!({"notifications": {"resourcesListChanged": true}})),
    );
    assert_eq!(
        discover.pointer("/result/capabilities/resources"),
        Some(&json!({})),
        "MCP client roots leave no folder to watch, so discover must not offer it: {discover}"
    );
    assert_eq!(
        listen.pointer("/error/code").and_then(Value::as_i64),
        Some(-32601),
        "MCP client roots leave no folder to watch, so listen must be refused: {listen}"
    );
    client.close();
}

#[test]
fn mcp_subscription_reports_rule_changes() {
    let dir = rules_root();
    let root = dir.path();
    let mut client = McpClient::stdio(root);
    let filter = json!({"resourcesListChanged": true, "resourceSubscriptions": ["xpd://rules"]});
    let id = client.listen(&filter);
    assert_acknowledged(&client.next_on_subscription(id), id, &filter);
    let next = |client: &McpClient| [(); 2].map(|()| client.next_on_subscription(id));

    swap_file(
        root,
        "local-rules/custom-check.yml",
        &rule_yaml("custom-check", "edited"),
    );
    assert_catalog_change(&next(&client), id, "editing a rule");
    swap_file(
        root,
        "local-rules/second-check.yml",
        &rule_yaml("second-check", "v1"),
    );
    assert_catalog_change(&next(&client), id, "adding a rule");
    let listed = client.call("resources/read", Some(json!({"uri": "xpd://rules"})));
    assert!(
        listed.to_string().contains("second-check"),
        "MCP catalog must hold the rule that the notification announced"
    );
    fs::remove_file(root.join("local-rules/second-check.yml")).unwrap();
    assert_catalog_change(&next(&client), id, "deleting a rule");
    swap_file(root, "sgconfig.yml", "ruleDirs: []\n");
    assert_catalog_change(&next(&client), id, "editing sgconfig.yml");
    client.close();
}

#[test]
fn mcp_subscription_keeps_a_change_made_right_after_the_acknowledgment() {
    let dir = rules_root();
    let root = dir.path();
    let mut client = McpClient::stdio(root);
    let filter = json!({"resourceSubscriptions": ["xpd://rules"]});
    for round in 0..8 {
        let id = client.listen(&filter);
        assert_acknowledged(&client.next_on_subscription(id), id, &filter);
        swap_file(
            root,
            "local-rules/custom-check.yml",
            &rule_yaml("custom-check", &"x".repeat(10 + round)),
        );
        let updated = client.next_on_subscription(id);
        assert_eq!(
            method_of(&updated),
            Some("notifications/resources/updated"),
            "MCP subscription lost the change of round {round}: {updated}"
        );
    }
    client.close();
}

#[test]
fn mcp_subscription_accepts_only_what_xpd_serves() {
    let dir = rules_root();
    let mut client = McpClient::stdio(dir.path());
    let served = json!([
        "xpd://rules",
        "xpd://rules/pandas",
        "xpd://rules/pandas/no-inplace"
    ]);
    let mut uris = served.as_array().unwrap().clone();
    for unserved in [
        "xpd://version",
        "xpd://rules/",
        "xpd://rules/pandas/",
        "xpd://rules//no-inplace",
        "xpd://rules/pandas/no-inplace/extra",
        "file:///etc/hosts",
    ] {
        uris.push(json!(unserved));
    }
    let mixed = client.listen(&json!({
        "toolsListChanged": true,
        "promptsListChanged": true,
        "resourceSubscriptions": uris
    }));
    assert_acknowledged(
        &client.next_on_subscription(mixed),
        mixed,
        &json!({"resourceSubscriptions": served}),
    );
    let nothing = client.listen(&json!({"resourceSubscriptions": ["file:///etc/hosts"]}));
    assert_acknowledged(&client.next_on_subscription(nothing), nothing, &json!({}));
    client.close();
}

#[test]
fn mcp_cancelled_subscription_goes_silent() {
    let dir = rules_root();
    let root = dir.path();
    let mut client = McpClient::stdio(root);
    let filter = json!({"resourceSubscriptions": ["xpd://rules"]});
    let cancelled = client.listen(&filter);
    assert_acknowledged(&client.next_on_subscription(cancelled), cancelled, &filter);
    let open = client.listen(&filter);
    assert_acknowledged(&client.next_on_subscription(open), open, &filter);
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/cancelled",
        "params": {"requestId": cancelled}
    }));
    client.call("server/discover", None);
    for message in ["second", "third edit"] {
        swap_file(
            root,
            "local-rules/custom-check.yml",
            &rule_yaml("custom-check", message),
        );
        let msg = client
            .rx
            .recv_timeout(SUBSCRIPTION_DEADLINE)
            .expect("the open MCP subscription must report the change");
        assert_eq!(
            (method_of(&msg), subscription_id(&msg)),
            (Some("notifications/resources/updated"), Some(open)),
            "MCP must send nothing for a cancelled subscription: {msg}"
        );
    }
    client.close();
}

#[test]
fn mcp_stdin_close_ends_an_open_subscription() {
    let dir = rules_root();
    let mut client = McpClient::stdio(dir.path());
    let filter = json!({"resourcesListChanged": true});
    let id = client.listen(&filter);
    assert_acknowledged(&client.next_on_subscription(id), id, &filter);
    drop(client.stdin.take());
    let closed = client.next_on_subscription(id);
    assert_eq!(
        closed.pointer("/result/resultType").and_then(Value::as_str),
        Some("complete"),
        "MCP must end the subscription gracefully when stdin closes: {closed}"
    );
    assert_eq!(
        wait_child(client.child, Duration::from_secs(3)),
        Some(0),
        "an open MCP subscription must not hold up server shutdown"
    );
}

fn next_sse_message(reader: &mut BufReader<TcpStream>) -> Value {
    let deadline = Instant::now() + SUBSCRIPTION_DEADLINE;
    let mut line = String::new();
    loop {
        assert!(
            Instant::now() < deadline,
            "MCP HTTP subscription sent no message in time"
        );
        line.clear();
        let read = reader.read_line(&mut line).unwrap();
        assert!(read > 0, "MCP HTTP subscription stream ended early");
        if let Some(data) = line.trim().strip_prefix("data:")
            && !data.trim().is_empty()
        {
            return serde_json::from_str(data).unwrap();
        }
    }
}

#[test]
fn mcp_http_subscription_reports_changes_until_the_stream_closes() {
    let dir = rules_root();
    let root = dir.path();
    let port = free_port();
    let proc = start_mcp_http(root, "127.0.0.1", port, &clean_env);
    let filter = json!({"resourcesListChanged": true, "resourceSubscriptions": ["xpd://rules"]});
    let payload = json!({
        "jsonrpc": "2.0", "id": 7, "method": "subscriptions/listen",
        "params": {"_meta": meta_2026(), "notifications": filter}
    })
    .to_string();
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(SUBSCRIPTION_DEADLINE))
        .unwrap();
    write!(
        stream,
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2026-07-28\r\n\
         Mcp-Method: subscriptions/listen\r\nContent-Length: {}\r\n\r\n{payload}",
        payload.len()
    )
    .unwrap();
    let mut reader = BufReader::new(stream);
    let mut status = String::new();
    reader.read_line(&mut status).unwrap();
    assert!(
        status.starts_with("HTTP/1.1 200"),
        "MCP HTTP subscriptions/listen must open a stream, got {status:?}"
    );
    assert_acknowledged(&next_sse_message(&mut reader), 7, &filter);
    swap_file(
        root,
        "local-rules/custom-check.yml",
        &rule_yaml("custom-check", "edited"),
    );
    let change = [(); 2].map(|()| next_sse_message(&mut reader));
    assert_catalog_change(&change, 7, "editing a rule over HTTP");
    drop(reader);
    let (payload, headers) = discover_2026_request();
    let (code, body) = http_post(port, &payload, &headers);
    stop_proc(proc);
    assert_eq!(
        code, 200,
        "MCP HTTP must keep serving after a subscriber leaves: {body}"
    );
}
