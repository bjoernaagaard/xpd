"""Drive real stdio and HTTP JSON-RPC against `xpd lsp` and native `xpd mcp`."""

import ipaddress
import json
import os
import pathlib
import secrets
import select
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor

from _gate_lib import drop_git_environment

ROOT = pathlib.Path(__file__).resolve().parents[2]
EXPECTED_MCP_TOOLS = {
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
}
EDIT_MCP_TOOLS = {
    "fix",
    "fix_apply_plan",
    "index",
}
CLI_ONLY_COMMANDS = {
    "commands",
    "completions",
    "lsp",
    "mcp",
    "skill",
}
CLI_TO_MCP_TOOL_MAP = {
    "plan": "fix_plan",
    "apply-plan": "fix_apply_plan",
}
EXPECTED_MCP_PROMPTS = {
    "lint_and_fix",
    "review",
    "refactor_data_logic",
    "build_pipeline",
}
META_2026 = {
    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
    "io.modelcontextprotocol/clientInfo": {"name": "xpd-protocol-gate", "version": "1.0"},
    "io.modelcontextprotocol/clientCapabilities": {
        "extensions": {"io.modelcontextprotocol/tasks": {}},
        "roots": {},
    },
}


class LspClient:
    def __init__(self, binary: str, cwd: pathlib.Path) -> None:
        self.proc = subprocess.Popen(
            [binary, "lsp"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=cwd,
        )
        self.buf = bytearray()
        self.next_id = 1

    def send(self, payload: dict) -> None:
        assert self.proc.stdin is not None
        body = json.dumps(payload).encode("utf-8")
        header = f"Content-Length: {len(body)}\r\n\r\n".encode("ascii")
        self.proc.stdin.write(header + body)
        self.proc.stdin.flush()

    def request(self, method: str, params: object) -> int:
        req_id = self.next_id
        self.next_id += 1
        self.send({"jsonrpc": "2.0", "id": req_id, "method": method, "params": params})
        return req_id

    def notify(self, method: str, params: object) -> None:
        self.send({"jsonrpc": "2.0", "method": method, "params": params})

    def read_message(self, timeout: float = 10.0) -> dict:
        assert self.proc.stdout is not None
        fd = self.proc.stdout.fileno()
        deadline = time.monotonic() + timeout
        while True:
            sep = self.buf.find(b"\r\n\r\n")
            if sep != -1:
                headers = self.buf[:sep].decode("ascii", errors="replace")
                length = None
                for line in headers.split("\r\n"):
                    if line.lower().startswith("content-length:"):
                        length = int(line.split(":", 1)[1].strip())
                if length is None:
                    raise RuntimeError(f"LSP frame missing Content-Length: {headers!r}")
                body_start = sep + 4
                if len(self.buf) >= body_start + length:
                    body = bytes(self.buf[body_start : body_start + length])
                    del self.buf[: body_start + length]
                    return json.loads(body.decode("utf-8"))
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("timed out waiting for LSP message")
            ready, _, _ = select.select([fd], [], [], remaining)
            if not ready:
                raise TimeoutError("timed out waiting for LSP stdout")
            chunk = os.read(fd, 65536)
            if not chunk:
                stderr_text = ""
                if self.proc.stderr is not None:
                    sfd = self.proc.stderr.fileno()
                    sready, _, _ = select.select([sfd], [], [], 0.05)
                    if sready:
                        stderr_text = os.read(sfd, 65536).decode("utf-8", errors="replace")
                raise EOFError(f"LSP stdout closed unexpectedly; stderr={stderr_text!r}")
            self.buf.extend(chunk)

    def wait_for_response(self, req_id: int, timeout: float = 10.0) -> tuple[dict, list[dict]]:
        notifications: list[dict] = []
        deadline = time.monotonic() + timeout
        while True:
            msg = self.read_message(timeout=max(0.1, deadline - time.monotonic()))
            if msg.get("id") == req_id and ("result" in msg or "error" in msg):
                return msg, notifications
            notifications.append(msg)

    def wait_for_diagnostics(self, uri: str, timeout: float = 10.0) -> dict:
        deadline = time.monotonic() + timeout
        while True:
            msg = self.read_message(timeout=max(0.1, deadline - time.monotonic()))
            if (
                msg.get("method") == "textDocument/publishDiagnostics"
                and msg.get("params", {}).get("uri") == uri
            ):
                return msg["params"]

    def close(self) -> int:
        if self.proc.stdin and not self.proc.stdin.closed:
            self.proc.stdin.close()
        try:
            return self.proc.wait(timeout=10.0)
        finally:
            if self.proc.poll() is None:
                self.proc.kill()
                self.proc.wait(timeout=5.0)


def check_lsp(binary: str, errors: list[str]) -> None:
    with tempfile.TemporaryDirectory(prefix="xpd-lsp-gate-") as tmp:
        root = pathlib.Path(tmp)
        sample = root / "bad.py"
        dirty_text = (
            "import pandas as pd\n"
            "df = pd.DataFrame({'a': [1, 2]})\n"
            "for i, row in df.iterrows():\n"
            "    print(i, row)\n"
        )
        sample.write_text(dirty_text, encoding="utf-8")
        uri = sample.as_uri()
        client = LspClient(binary, root)
        try:
            init_id = client.request(
                "initialize",
                {
                    "processId": os.getpid(),
                    "rootUri": root.as_uri(),
                    "capabilities": {},
                },
            )
            init_resp, _ = client.wait_for_response(init_id)
            if "error" in init_resp:
                errors.append(f"LSP initialize failed: {init_resp['error']}")
                return
            server_name = init_resp.get("result", {}).get("serverInfo", {}).get("name")
            if server_name != "xpd":
                errors.append(f"LSP initialize serverInfo.name={server_name!r}, expected 'xpd'")

            client.notify("initialized", {})

            client.notify(
                "textDocument/didOpen",
                {
                    "textDocument": {
                        "uri": uri,
                        "languageId": "python",
                        "version": 1,
                        "text": dirty_text,
                    }
                },
            )
            opened_diags = client.wait_for_diagnostics(uri)
            if not opened_diags.get("diagnostics"):
                errors.append("LSP didOpen produced no diagnostics for dirty pandas.iterrows file")

            client.notify(
                "textDocument/didChange",
                {
                    "textDocument": {"uri": uri, "version": 2},
                    "contentChanges": [
                        {
                            "range": {
                                "start": {"line": 2, "character": 0},
                                "end": {"line": 4, "character": 0},
                            },
                            "text": "total = df['a'].sum()\n",
                        }
                    ],
                },
            )
            changed_diags = client.wait_for_diagnostics(uri)
            if changed_diags.get("diagnostics"):
                errors.append(
                    f"LSP incremental didChange left unexpected diagnostics: {changed_diags['diagnostics']}"
                )

            client.notify("textDocument/didClose", {"textDocument": {"uri": uri}})
            closed_diags = client.wait_for_diagnostics(uri)
            if closed_diags.get("diagnostics"):
                errors.append(
                    f"LSP didClose did not clear diagnostics: {closed_diags['diagnostics']}"
                )

            bad_uri_id = client.request(
                "textDocument/hover",
                {
                    "textDocument": {"uri": "not a valid uri"},
                    "position": {"line": 0, "character": 0},
                },
            )
            bad_uri_resp, _ = client.wait_for_response(bad_uri_id)
            bad_uri_code = bad_uri_resp.get("error", {}).get("code")
            if bad_uri_code != -32602:
                errors.append(
                    f"LSP invalid URI hover returned code {bad_uri_code!r}, expected -32602 (InvalidParams)"
                )

            unknown_id = client.request("xpd/nonexistentMethod", {})
            unknown_resp, _ = client.wait_for_response(unknown_id)
            unknown_code = unknown_resp.get("error", {}).get("code")
            if unknown_code != -32601:
                errors.append(
                    f"LSP unknown method returned code {unknown_code!r}, expected -32601 (MethodNotFound)"
                )

            shutdown_id = client.request("shutdown", None)
            shutdown_resp, _ = client.wait_for_response(shutdown_id)
            if "error" in shutdown_resp:
                errors.append(f"LSP shutdown returned error: {shutdown_resp['error']}")

            post_shutdown_id = client.request(
                "textDocument/hover",
                {
                    "textDocument": {"uri": uri},
                    "position": {"line": 0, "character": 0},
                },
            )
            post_shutdown_resp, _ = client.wait_for_response(post_shutdown_id)
            post_shutdown_code = post_shutdown_resp.get("error", {}).get("code")
            if post_shutdown_code != -32600:
                errors.append(
                    f"LSP post-shutdown request returned code {post_shutdown_code!r}, expected -32600"
                )

            client.notify("exit", None)
            exit_code = client.close()
            if exit_code != 0:
                errors.append(f"LSP exited with {exit_code} after shutdown+exit, expected 0")
        except Exception as exc:
            client.close()
            errors.append(f"LSP session failed: {exc}")


class McpClient:
    def __init__(self, cmd: list[str], cwd: pathlib.Path, env: dict[str, str]) -> None:
        self.proc = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=cwd,
            env=env,
        )
        self.buf = bytearray()
        self.next_id = 1

    def send(self, payload: dict) -> None:
        assert self.proc.stdin is not None
        line = (json.dumps(payload) + "\n").encode("utf-8")
        self.proc.stdin.write(line)
        self.proc.stdin.flush()

    def request(self, method: str, params: dict | None = None, *, v2026: bool = True) -> int:
        req_id = self.next_id
        self.next_id += 1
        payload: dict[str, object] = dict(params or {})
        if v2026:
            payload["_meta"] = META_2026
        self.send({"jsonrpc": "2.0", "id": req_id, "method": method, "params": payload})
        return req_id

    def notify(self, method: str, params: object | None = None) -> None:
        msg: dict[str, object] = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            msg["params"] = params
        self.send(msg)

    def read_message(self, timeout: float = 15.0) -> dict:
        assert self.proc.stdout is not None
        fd = self.proc.stdout.fileno()
        deadline = time.monotonic() + timeout
        while True:
            nl = self.buf.find(b"\n")
            if nl != -1:
                raw = bytes(self.buf[:nl]).strip()
                del self.buf[: nl + 1]
                if not raw:
                    continue
                return json.loads(raw.decode("utf-8"))
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("timed out waiting for MCP message")
            ready, _, _ = select.select([fd], [], [], remaining)
            if not ready:
                raise TimeoutError("timed out waiting for MCP stdout")
            chunk = os.read(fd, 65536)
            if not chunk:
                stderr_text = ""
                if self.proc.stderr is not None:
                    sfd = self.proc.stderr.fileno()
                    sready, _, _ = select.select([sfd], [], [], 0.05)
                    if sready:
                        stderr_text = os.read(sfd, 65536).decode("utf-8", errors="replace")
                raise EOFError(f"MCP stdout closed unexpectedly; stderr={stderr_text!r}")
            self.buf.extend(chunk)

    def wait_for_response(self, req_id: int, timeout: float = 15.0) -> dict:
        deadline = time.monotonic() + timeout
        while True:
            msg = self.read_message(timeout=max(0.1, deadline - time.monotonic()))
            if msg.get("id") == req_id and ("result" in msg or "error" in msg):
                return msg

    def call(
        self, method: str, params: dict | None = None, *, timeout: float = 15.0, v2026: bool = True
    ) -> dict:
        req_id = self.request(method, params, v2026=v2026)
        return self.wait_for_response(req_id, timeout=timeout)

    def close(self) -> int:
        if self.proc.stdin and not self.proc.stdin.closed:
            self.proc.stdin.close()
        try:
            return self.proc.wait(timeout=10.0)
        finally:
            if self.proc.poll() is None:
                self.proc.kill()
                self.proc.wait(timeout=5.0)


def is_mcp_error(resp: dict) -> bool:
    return "error" in resp or bool(resp.get("result", {}).get("isError"))


def mcp_error_text(resp: dict) -> str:
    if "error" in resp:
        return str(resp["error"].get("message", ""))
    parts = resp.get("result", {}).get("content", [])
    return " ".join(str(p.get("text", "")) for p in parts if isinstance(p, dict))


def find_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def check_mcp_stdio(binary: str, root: pathlib.Path, errors: list[str]) -> None:
    env = os.environ.copy()
    env.pop("XPD_MCP_ROOT", None)
    env.pop("XPD_MCP_USE_CLIENT_ROOTS", None)
    env.pop("XPD_MCP_AUTH_TOKEN", None)
    client = McpClient([binary, "mcp", "--root", str(root)], root, env)
    try:
        disc_resp = client.call("server/discover")
        if "error" in disc_resp:
            errors.append(f"MCP server/discover failed: {disc_resp['error']}")
            return
        disc = disc_resp.get("result", {})
        server_info = (disc.get("_meta") or {}).get("io.modelcontextprotocol/serverInfo") or {}
        if server_info.get("name") != "xpd":
            errors.append(f"MCP serverInfo.name={server_info.get('name')!r}, expected 'xpd'")
        if "2026-07-28" not in (disc.get("supportedVersions") or []):
            errors.append(
                f"MCP supportedVersions missing 2026-07-28: {disc.get('supportedVersions')!r}"
            )
        caps = disc.get("capabilities") or {}
        errors.extend(
            f"MCP capabilities missing {cap_key!r}: {caps!r}"
            for cap_key in ("tools", "resources", "prompts", "completions")
            if cap_key not in caps
        )
        exts = caps.get("extensions") or {}
        if "io.modelcontextprotocol/tasks" not in exts:
            errors.append(f"MCP extensions missing 'io.modelcontextprotocol/tasks': {exts!r}")
        if "io.modelcontextprotocol/skills" in exts:
            errors.append(f"MCP extensions must not advertise SEP-2640 skills: {exts!r}")
        instructions = disc.get("instructions") or ""
        if not instructions.strip():
            errors.append("MCP server/discover missing self-contained instructions")
        errors.extend(
            f"MCP server instructions must not reference {forbidden!r}"
            for forbidden in ("skill://", "SKILL.md")
            if forbidden in instructions
        )
        errors.extend(
            f"MCP server instructions missing v11 capability {phrase!r}"
            for phrase in ("python", "similar_to", "write_vectors")
            if phrase not in instructions
        )

        list_resp = client.call("tools/list")
        list_res = list_resp.get("result", {})
        if list_res.get("ttlMs") != 3_600_000 or list_res.get("cacheScope") != "public":
            errors.append(
                f"MCP tools/list must advertise static SEP-2549 cache hints (ttlMs=3600000, cacheScope='public'): {list_res.get('ttlMs')!r}, {list_res.get('cacheScope')!r}"
            )
        tool_map = {t["name"]: t for t in list_res.get("tools", [])}
        tools = set(tool_map)
        if tools != EXPECTED_MCP_TOOLS:
            errors.append(
                f"MCP tools/list mismatch: got {sorted(tools)}, expected {sorted(EXPECTED_MCP_TOOLS)}"
            )
        cli_cmds_raw = json.loads(subprocess.check_output([binary, "commands"], text=True))
        cli_subcommands = {
            entry["name"].removeprefix("xpd ")
            for entry in cli_cmds_raw
            if isinstance(entry, dict) and str(entry.get("name", "")).startswith("xpd ")
        }
        required_from_cli = {
            CLI_TO_MCP_TOOL_MAP.get(cmd, cmd.replace("-", "_"))
            for cmd in cli_subcommands - CLI_ONLY_COMMANDS
        }
        missing_cli_parity = sorted(required_from_cli - tools)
        if missing_cli_parity:
            errors.append(
                f"CLI-to-MCP parity drift: CLI commands missing MCP tools: {missing_cli_parity}"
            )
        for name, spec in tool_map.items():
            in_schema = spec.get("inputSchema")
            if not in_schema or not spec.get("outputSchema"):
                errors.append(f"MCP tool `{name}` missing inputSchema or outputSchema")
            elif in_schema.get("type") != "object" or "title" in in_schema:
                errors.append(
                    f"MCP tool `{name}` inputSchema must come from rmcp schema_for_input (object without top-level title): {in_schema!r}"
                )
        find_desc = str(tool_map.get("find", {}).get("description", ""))
        if "code" not in find_desc or "similar_to" not in find_desc:
            errors.append(
                f"MCP `find` description missing v11 code/similar_to guidance: {find_desc!r}"
            )
        index_desc = str(tool_map.get("index", {}).get("description", ""))
        if "private" not in index_desc or "code" not in index_desc:
            errors.append(
                f"MCP `index` description missing v11 private/code-vector guidance: {index_desc!r}"
            )

        for list_method in (
            "tools/list",
            "resources/list",
            "resources/templates/list",
            "prompts/list",
        ):
            bad_cursor = client.call(list_method, {"cursor": "unexpected-cursor"})
            if bad_cursor.get("error", {}).get("code") != -32602:
                errors.append(
                    f"MCP `{list_method}` with unknown cursor must return -32602 InvalidParams: {bad_cursor}"
                )
        for edit_name in sorted(EDIT_MCP_TOOLS):
            ann = tool_map.get(edit_name, {}).get("annotations") or {}
            if (
                ann.get("readOnlyHint") is not False
                or ann.get("openWorldHint") is not False
                or ann.get("destructiveHint") is not False
                or ann.get("idempotentHint") is not False
            ):
                errors.append(f"MCP `{edit_name}` annotations must match EDITS_FILES: {ann!r}")
        for ro_name in sorted(EXPECTED_MCP_TOOLS - EDIT_MCP_TOOLS):
            ann = tool_map.get(ro_name, {}).get("annotations") or {}
            if ann.get("readOnlyHint") is not True:
                errors.append(f"MCP `{ro_name}` must set readOnlyHint=true: {ann!r}")

        res_resp = client.call("resources/list")
        res_uris = {r["uri"] for r in res_resp.get("result", {}).get("resources", [])}
        errors.extend(
            f"MCP resources/list missing {req_uri!r}"
            for req_uri in ("xpd://version", "xpd://rules")
            if req_uri not in res_uris
        )
        skill_res = sorted(uri for uri in res_uris if uri.startswith("skill://"))
        if skill_res:
            errors.append(f"MCP resources/list must not expose skill:// URIs: {skill_res}")
        denied_skill = client.call("resources/read", {"uri": "skill://xpd/SKILL.md"})
        if not is_mcp_error(denied_skill):
            errors.append(f"MCP resources/read unexpectedly served skill:// URI: {denied_skill}")

        tpl_resp = client.call("resources/templates/list")
        tpl_uris = {
            t["uriTemplate"] for t in tpl_resp.get("result", {}).get("resourceTemplates", [])
        }
        errors.extend(
            f"MCP resources/templates/list missing {req_tpl!r}"
            for req_tpl in ("xpd://rules/{package}", "xpd://rules/{package}/{rule}")
            if req_tpl not in tpl_uris
        )

        for read_uri in (
            "xpd://version",
            "xpd://rules",
            "xpd://rules/pandas",
            "xpd://rules/pandas/chained-assignment",
        ):
            r_resp = client.call("resources/read", {"uri": read_uri})
            r_res = r_resp.get("result", {})
            if "error" in r_resp or not r_res.get("contents"):
                errors.append(f"MCP resources/read `{read_uri}` failed: {r_resp}")
            elif "ttlMs" not in r_res or "cacheScope" not in r_res:
                errors.append(f"MCP resources/read `{read_uri}` missing SEP-2549 cache hints")
        unknown_rule = client.call("resources/read", {"uri": "xpd://rules/pandas/no-such-rule"})
        if "uvx xpd@latest catalog" not in str(unknown_rule.get("error", {}).get("message", "")):
            errors.append(
                f"MCP unknown rule must point at `uvx xpd@latest catalog`: {unknown_rule}"
            )

        prompts_resp = client.call("prompts/list")
        prompt_list = prompts_resp.get("result", {}).get("prompts", [])
        prompt_names = {p["name"] for p in prompt_list}
        if prompt_names != EXPECTED_MCP_PROMPTS:
            errors.append(
                f"MCP prompts/list mismatch: {sorted(prompt_names)} != {sorted(EXPECTED_MCP_PROMPTS)}"
            )
        refactor_prompt = next(
            (p for p in prompt_list if p.get("name") == "refactor_data_logic"), {}
        )
        if "uvx xpd@latest equiv" in str(refactor_prompt.get("description", "")):
            errors.append(
                f"MCP prompt `refactor_data_logic` description should reference MCP `equiv`, not CLI launch: {refactor_prompt!r}"
            )

        for p_name, p_args in (
            ("lint_and_fix", {"path": "sample.py"}),
            ("review", {"target": "sample.py", "package": "pandas"}),
            ("refactor_data_logic", {"path": "sample.py", "goal": "replace loop"}),
            ("build_pipeline", {"data": "train.csv", "target": "y"}),
        ):
            get_p_resp = client.call("prompts/get", {"name": p_name, "arguments": p_args})
            msgs = get_p_resp.get("result", {}).get("messages") or []
            if "error" in get_p_resp or not msgs:
                errors.append(f"MCP prompts/get `{p_name}` failed: {get_p_resp}")
            else:
                p_text = " ".join(
                    str((m.get("content") or {}).get("text", ""))
                    for m in msgs
                    if isinstance(m, dict)
                )
                errors.extend(
                    f"MCP prompt `{p_name}` must not reference {forbidden!r}"
                    for forbidden in ("skill://", "SKILL.md")
                    if forbidden in p_text
                )

        comp_pkg_resp = client.call(
            "completion/complete",
            {
                "ref": {"type": "ref/resource", "uri": "xpd://rules/{package}"},
                "argument": {"name": "package", "value": "pan"},
            },
        )
        pkg_vals = comp_pkg_resp.get("result", {}).get("completion", {}).get("values", [])
        if "pandas" not in pkg_vals:
            errors.append(f"MCP completion for package 'pan' missing 'pandas': {pkg_vals!r}")

        comp_rule_resp = client.call(
            "completion/complete",
            {
                "ref": {"type": "ref/resource", "uri": "xpd://rules/{package}/{rule}"},
                "argument": {"name": "rule", "value": "chained"},
                "context": {"arguments": {"package": "pandas"}},
            },
        )
        rule_vals = comp_rule_resp.get("result", {}).get("completion", {}).get("values", [])
        if "chained-assignment" not in rule_vals:
            errors.append(
                f"MCP context-filtered completion for rule 'chained' missing 'chained-assignment': {rule_vals!r}"
            )

        dirty_fix = root / "dirty_fix.py"
        dirty_fix.write_text(
            "import numpy as np\n\ndef f(x, y):\n    return np.alltrue(x) and bool(y)\n",
            encoding="utf-8",
        )
        local_mod = root / "local_mod.py"
        local_mod.write_text(
            "def greet(name: str = 'world') -> str:\n"
            "    return f'hi {name}'\n\n"
            "def _helper(value: int) -> int:\n"
            "    return value + 1\n",
            encoding="utf-8",
        )
        facade = root / "facade"
        facade.mkdir()
        (facade / "__init__.py").write_text("from .public import greet\n")
        (facade / "public.py").write_text("from .core import greet\n__all__ = ['greet']\n")
        (facade / "core.py").write_text("def greet(name): return name\n")
        (facade / "use.py").write_text("from facade import greet as hello\nhello(name='world')\n")
        eq_a = root / "eq_a.py"
        eq_b = root / "eq_b.py"
        eq_a.write_text("result = [1, 2, 3]\n", encoding="utf-8")
        eq_b.write_text("result = [1, 2, 3]\n", encoding="utf-8")

        valid_calls: list[tuple[str, dict]] = [
            ("check", {"paths": ["dirty_fix.py"]}),
            ("audit", {"paths": ["dirty_fix.py"], "strict_clean": True}),
            ("fix", {"paths": ["dirty_fix.py"]}),
            ("audit", {"paths": ["dirty_fix.py"], "strict_clean": True}),
            ("map", {"paths": ["."]}),
            ("index", {"target": "local_mod.py"}),
            ("index", {"target": "facade"}),
            (
                "discovery_gate",
                {
                    "paths": ["facade"],
                    "discovery": {
                        "question": {"task": "greet by name"},
                        "candidates": {
                            "symbols": [
                                {"name": "facade.greet", "kind": "symbol", "package": "facade"}
                            ]
                        },
                        "choice": {
                            "name": "facade.greet",
                            "reason": "Public export",
                            "symbols": ["facade.greet"],
                        },
                    },
                },
            ),
            ("find", {"query": "merge dataframes"}),
            ("find", {"query": "pandas.DataFrame.merge", "exact": True}),
            ("find", {"role": "splitters", "limit": 3}),
            ("catalog", {"rules": ["pandas/chained-assignment"], "include_doc": True}),
            ("equiv", {"scripts": ["eq_a.py", "eq_b.py"]}),
            ("fix_plan", {"paths": ["sample.py"]}),
            ("fix_apply_plan", {"answers": [], "paths": ["sample.py"]}),
            (
                "discovery_gate",
                {
                    "paths": ["sample.py"],
                    "discovery": {
                        "question": {"task": "build dataframe"},
                        "candidates": {
                            "symbols": [
                                {
                                    "name": "pandas.DataFrame",
                                    "kind": "symbol",
                                    "package": "pandas",
                                    "callable": "class",
                                    "parameters": ["data"],
                                    "summary": "Two-dimensional table.",
                                    "members": [],
                                    "rules": [],
                                }
                            ]
                        },
                        "choice": {
                            "name": "pandas.DataFrame",
                            "reason": "Direct table construction.",
                            "symbols": ["pandas.DataFrame"],
                        },
                    },
                },
            ),
        ]
        audit_seen = 0
        timings: list[str] = []
        for tool_name, arguments in valid_calls:
            started = time.monotonic()
            try:
                resp = client.call(
                    "tools/call", {"name": tool_name, "arguments": arguments}, timeout=20.0
                )
            except (TimeoutError, EOFError) as exc:
                elapsed = time.monotonic() - started
                errors.append(
                    f"MCP valid call `{tool_name}` failed after {elapsed:.1f}s ({exc}); "
                    f"earlier calls: {', '.join(timings) or 'none'}"
                )
                raise
            timings.append(f"{tool_name} {time.monotonic() - started:.1f}s")
            if is_mcp_error(resp):
                errors.append(f"MCP valid call `{tool_name}` failed: {resp}")
                continue
            sc = resp.get("result", {}).get("structuredContent")
            if not sc:
                errors.append(f"MCP valid call `{tool_name}` missing structuredContent: {resp}")
                continue
            if tool_name == "check" and not sc.get("issues"):
                errors.append(f"MCP check expected diagnostics on dirty_fix.py, got {sc!r}")
            elif tool_name == "fix" and sc.get("fixed", 0) < 1:
                errors.append(f"MCP fix expected >=1 fixed issue on dirty_fix.py, got {sc!r}")
            elif tool_name == "audit":
                audit_seen += 1
                if audit_seen == 1:
                    nxt = sc.get("next") or {}
                    if sc.get("strict_clean") is not False or nxt.get("tool") not in {
                        "check",
                        "fix_plan",
                    }:
                        errors.append(f"MCP dirty audit missing MCP next.tool guidance: {sc!r}")
                    if not str(nxt.get("command", "")).startswith("uvx xpd@latest "):
                        errors.append(f"MCP audit next.command must launch uvx xpd@latest: {nxt!r}")
                elif sc.get("strict_clean") is not True or sc.get("next") is not None:
                    errors.append(f"MCP clean audit expected strict_clean=true, next=null: {sc!r}")
            elif tool_name == "map" and sc.get("total_files", 0) < 1:
                errors.append(f"MCP map expected >=1 Python file, got {sc!r}")
            elif (
                tool_name == "index"
                and arguments["target"] == "local_mod.py"
                and sc.get("entries", 0) != 2
            ):
                errors.append(
                    f"MCP index expected 2 entries (public + local private) for local_mod.py, got {sc!r}"
                )
            elif tool_name == "find" and arguments.get("exact"):
                if (sc.get("entry") or {}).get("name") != "pandas.DataFrame.merge":
                    errors.append(f"MCP find exact mismatch: {sc!r}")
            elif tool_name == "catalog":
                if sc.get("total") != 1 or not (sc.get("rules") or [{}])[0].get("doc"):
                    errors.append(f"MCP catalog include_doc mismatch: {sc!r}")
            elif tool_name == "equiv" and "equivalent" not in sc:
                errors.append(f"MCP equiv missing `equivalent` field: {sc!r}")
            elif tool_name == "discovery_gate":
                gate = sc.get("gate", {})
                if gate.get("passed") is not True:
                    errors.append(f"MCP discovery_gate expected passed=true, got {gate!r}")

        escape_calls: list[tuple[str, dict]] = [
            ("check", {"paths": ["../escape.py"]}),
            ("fix", {"paths": ["../escape.py"]}),
            ("audit", {"paths": ["../escape.py"]}),
            ("map", {"paths": ["../escape.py"]}),
            ("index", {"target": "../escape.py"}),
            ("equiv", {"scripts": ["../escape.py", "eq_b.py"]}),
        ]
        for tool_name, arguments in escape_calls:
            esc = client.call("tools/call", {"name": tool_name, "arguments": arguments})
            if not is_mcp_error(esc):
                errors.append(f"MCP `{tool_name}` unexpectedly allowed path outside root: {esc}")

        bad_disc_resp = client.call(
            "tools/call",
            {
                "name": "discovery_gate",
                "arguments": {
                    "paths": ["sample.py"],
                    "discovery": {
                        "question": {"task": "read csv"},
                        "candidates": {
                            "symbols": [
                                {
                                    "name": "pandas.read_csv",
                                    "kind": "symbol",
                                    "package": "pandas",
                                    "callable": "function",
                                    "parameters": ["filepath_or_buffer"],
                                    "summary": "Read CSV.",
                                    "members": [],
                                    "rules": [],
                                }
                            ]
                        },
                        "choice": {
                            "name": "pandas.read_csv",
                            "reason": "Load CSV.",
                            "symbols": ["pandas.read_csv"],
                        },
                    },
                },
            },
        )
        if is_mcp_error(bad_disc_resp):
            errors.append(
                f"MCP failing discovery_gate returned error instead of proof: {bad_disc_resp}"
            )
        else:
            bad_gate = bad_disc_resp.get("result", {}).get("structuredContent", {}).get("gate", {})
            if bad_gate.get("passed") is not False:
                errors.append(
                    f"MCP discovery_gate expected passed=false for uncalled symbol, got {bad_gate!r}"
                )

        task_resp = client.call(
            "tools/call",
            {"name": "fix_plan", "arguments": {"paths": ["sample.py"], "background": True}},
        )
        task_res = task_resp.get("result", {})
        task_id = task_res.get("taskId") or (task_res.get("task") or {}).get("taskId")
        if task_res.get("resultType") != "task" or not task_id:
            errors.append(f"MCP SEP-2663 background fix_plan did not return task: {task_resp}")
        else:
            deadline = time.monotonic() + 15.0
            final_task = None
            while time.monotonic() < deadline:
                g_resp = client.call("tasks/get", {"taskId": task_id}, timeout=10.0)
                t_res = g_resp.get("result", {})
                t_state = t_res.get("task", t_res)
                if t_state.get("status") in {"completed", "failed", "cancelled"}:
                    final_task = t_state
                    break
                time.sleep(0.05)
            if not final_task or final_task.get("status") != "completed":
                errors.append(f"MCP SEP-2663 task did not complete: {final_task!r}")

        public_only_idx = client.call(
            "tools/call",
            {
                "name": "index",
                "arguments": {"target": "local_mod.py", "include_private": False},
            },
        )
        public_only_sc = public_only_idx.get("result", {}).get("structuredContent") or {}
        if is_mcp_error(public_only_idx) or public_only_sc.get("entries") != 1:
            errors.append(
                f"MCP index include_private=false expected 1 public entry, got {public_only_idx}"
            )

        missing_code_vecs = client.call(
            "tools/call",
            {"name": "find", "arguments": {"code": "def f(x): return x + 1"}},
        )
        missing_code_text = mcp_error_text(missing_code_vecs)
        if not is_mcp_error(missing_code_vecs) or "uvx xpd@latest index" not in missing_code_text:
            errors.append(
                f"MCP find(code=...) without code vectors must guide to `uvx xpd@latest index`: {missing_code_vecs}"
            )

        find_task_resp = client.call(
            "tools/call",
            {"name": "find", "arguments": {"role": "splitters", "limit": 2, "background": True}},
        )
        find_task_res = find_task_resp.get("result", {})
        find_task_id = find_task_res.get("taskId") or (find_task_res.get("task") or {}).get(
            "taskId"
        )
        if find_task_res.get("resultType") != "task" or not find_task_id:
            errors.append(f"MCP SEP-2663 background find did not return task: {find_task_resp}")

        malformed_calls: list[tuple[str, dict, str]] = [
            ("fix_plan", {"paths": 123}, "validation error"),
            ("fix_apply_plan", {"paths": ["sample.py"]}, "validation error"),
            ("discovery_gate", {"paths": ["sample.py"]}, "validation error"),
            ("find", {"code": "def f(): return 1", "role": "splitters"}, "validation error"),
            ("find", {"similar_to": "local_mod.greet", "kind": "symbol"}, "validation error"),
            ("find", {"code": "def f(): return 1", "category": "data"}, "validation error"),
            (
                "find",
                {"query": "pandas.DataFrame", "exact": True, "package": "pandas"},
                "validation error",
            ),
        ]
        for tool_name, arguments, expected_phrase in malformed_calls:
            resp = client.call("tools/call", {"name": tool_name, "arguments": arguments})
            if not is_mcp_error(resp):
                errors.append(f"MCP malformed call `{tool_name}` unexpectedly succeeded: {resp}")
            elif expected_phrase.lower() not in mcp_error_text(resp).lower():
                errors.append(
                    f"MCP malformed call `{tool_name}` error lacked `{expected_phrase}`: {mcp_error_text(resp)!r}"
                )

        unknown_resp = client.call("tools/call", {"name": "xpd_unknown_tool", "arguments": {}})
        if not is_mcp_error(unknown_resp):
            errors.append(f"MCP unknown tool call unexpectedly succeeded: {unknown_resp}")
        elif "unknown tool" not in mcp_error_text(unknown_resp).lower():
            errors.append(
                f"MCP unknown tool error lacked 'unknown tool': {mcp_error_text(unknown_resp)!r}"
            )

        print(f"protocol surfaces: MCP tools/call timings: {', '.join(timings)}", file=sys.stderr)
        client.close()
    except Exception as exc:
        errors.append(f"MCP stdio session failed: {exc}")
        try:
            client.close()
        except subprocess.TimeoutExpired as close_exc:
            errors.append(f"MCP stdio server did not exit after the failure: {close_exc}")


def check_mcp_legacy_compat(binary: str, root: pathlib.Path, errors: list[str]) -> None:
    env = os.environ.copy()
    env.pop("XPD_MCP_ROOT", None)
    env.pop("XPD_MCP_USE_CLIENT_ROOTS", None)
    client = McpClient([binary, "mcp", "--root", str(root)], root, env)
    try:
        init_resp = client.call(
            "initialize",
            {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "xpd-legacy-gate", "version": "1.0"},
            },
            v2026=False,
        )
        if init_resp.get("result", {}).get("protocolVersion") != "2024-11-05":
            errors.append(f"MCP legacy 2024-11-05 negotiate failed: {init_resp}")
            return
        client.notify("notifications/initialized")
        list_resp = client.call("tools/list", {}, v2026=False)
        tools = {t["name"] for t in list_resp.get("result", {}).get("tools", [])}
        if tools != EXPECTED_MCP_TOOLS:
            errors.append(f"MCP legacy tools/list mismatch: {sorted(tools)}")
    except Exception as exc:
        errors.append(f"MCP legacy compat check failed: {exc}")
    finally:
        client.close()


def check_mcp_mrtr_roots(binary: str, root: pathlib.Path, errors: list[str]) -> None:
    env = os.environ.copy()
    env.pop("XPD_MCP_ROOT", None)
    env["XPD_MCP_USE_CLIENT_ROOTS"] = "1"
    client = McpClient([binary, "mcp"], root, env)
    try:
        first_resp = client.call(
            "tools/call", {"name": "fix_plan", "arguments": {"paths": ["sample.py"]}}
        )
        res = first_resp.get("result", {})
        if res.get("resultType") != "input_required" or "project_roots" not in (
            res.get("inputRequests") or {}
        ):
            errors.append(f"MCP MRTR roots expected input_required, got: {first_resp}")
            return

        second_resp = client.call(
            "tools/call",
            {
                "name": "fix_plan",
                "arguments": {"paths": ["sample.py"]},
                "inputResponses": {"project_roots": {"roots": [{"uri": root.as_uri()}]}},
            },
        )
        if is_mcp_error(second_resp) or not second_resp.get("result", {}).get("structuredContent"):
            errors.append(f"MCP MRTR roots resume failed: {second_resp}")
    except Exception as exc:
        errors.append(f"MCP MRTR roots check failed: {exc}")
    finally:
        client.close()


def _http_post_status(
    url: str,
    payload: bytes,
    headers: dict[str, str],
) -> tuple[int, str]:
    req = urllib.request.Request(url, data=payload, headers=headers, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=5.0) as resp:
            return resp.status, resp.read().decode("utf-8", errors="replace")
    except urllib.error.HTTPError as exc:
        body = exc.read().decode("utf-8", errors="replace")
        return exc.code, body


def _start_mcp_http(
    binary: str,
    root: pathlib.Path,
    bind: tuple[str, int],
    env: dict[str, str],
    errors: list[str],
) -> subprocess.Popen[bytes] | None:
    host, port = bind
    proc = subprocess.Popen(
        [
            binary,
            "mcp",
            "--root",
            str(root),
            "--transport",
            "http",
            "--host",
            host,
            "--port",
            str(port),
        ],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        cwd=root,
        env=env,
    )
    wildcard_v4 = str(ipaddress.IPv4Address(0))
    connect_host = "127.0.0.1" if host == wildcard_v4 else host
    deadline = time.monotonic() + 5.0
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            err_out = proc.stderr.read().decode("utf-8", errors="replace") if proc.stderr else ""
            errors.append(f"MCP HTTP server ({host}) exited early ({proc.returncode}): {err_out}")
            return None
        try:
            with socket.create_connection((connect_host, port), timeout=0.2):
                return proc
        except OSError:
            time.sleep(0.05)
    proc.terminate()
    proc.wait(timeout=5.0)
    errors.append(f"MCP HTTP server ({host}) failed to bind within 5s")
    return None


def _stop_proc(proc: subprocess.Popen[bytes]) -> None:
    proc.terminate()
    try:
        proc.wait(timeout=5.0)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait(timeout=5.0)


def check_mcp_http(binary: str, root: pathlib.Path, errors: list[str]) -> None:
    env_no_token = os.environ.copy()
    env_no_token.pop("XPD_MCP_AUTH_TOKEN", None)
    env_no_token.pop("XPD_MCP_ALLOWED_HOSTS", None)
    env_no_token.pop("XPD_MCP_ALLOWED_ORIGINS", None)
    denied = subprocess.run(
        [
            binary,
            "mcp",
            "--root",
            str(root),
            "--transport",
            "http",
            "--host",
            "198.51.100.1",
            "--port",
            "0",
        ],
        capture_output=True,
        text=True,
        env=env_no_token,
        timeout=10.0,
        check=False,
    )
    if denied.returncode == 0:
        errors.append(
            "MCP HTTP on non-loopback 198.51.100.1 without XPD_MCP_AUTH_TOKEN unexpectedly succeeded"
        )

    env_widened_no_token = dict(env_no_token, XPD_MCP_ALLOWED_HOSTS="remote.example")
    try:
        denied_widened = subprocess.run(
            [
                binary,
                "mcp",
                "--root",
                str(root),
                "--transport",
                "http",
                "--host",
                "127.0.0.1",
                "--port",
                "0",
            ],
            capture_output=True,
            text=True,
            env=env_widened_no_token,
            timeout=2.0,
            check=False,
        )
        if denied_widened.returncode == 0:
            errors.append(
                "MCP HTTP with non-loopback XPD_MCP_ALLOWED_HOSTS without XPD_MCP_AUTH_TOKEN unexpectedly succeeded"
            )
    except subprocess.TimeoutExpired:
        errors.append(
            "MCP HTTP with non-loopback XPD_MCP_ALLOWED_HOSTS without XPD_MCP_AUTH_TOKEN bound instead of refusing"
        )

    payload = json.dumps(
        {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "server/discover",
            "params": {"_meta": META_2026},
        }
    ).encode("utf-8")
    base_headers = {
        "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream",
        "MCP-Protocol-Version": "2026-07-28",
        "Mcp-Method": "server/discover",
    }

    loopback_port = find_free_port()
    loopback_proc = _start_mcp_http(
        binary, root, ("127.0.0.1", loopback_port), env_no_token, errors
    )
    if loopback_proc is not None:
        loopback_url = f"http://127.0.0.1:{loopback_port}/mcp"
        try:
            code, body = _http_post_status(loopback_url, payload, base_headers)
            if code != 200 or '"2026-07-28"' not in body:
                errors.append(
                    f"MCP HTTP loopback no-token valid request returned {code}: {body[:160]!r}"
                )
            code, _ = _http_post_status(
                loopback_url, payload, dict(base_headers, Host="evil.example")
            )
            if code != 403:
                errors.append(f"MCP HTTP loopback spoofed Host returned {code}, expected 403")
            code, _ = _http_post_status(
                loopback_url, payload, dict(base_headers, Origin="https://evil.example")
            )
            if code != 403:
                errors.append(f"MCP HTTP loopback foreign Origin returned {code}, expected 403")
            code, _ = _http_post_status(loopback_url, payload, dict(base_headers, Origin="null"))
            if code != 403:
                errors.append(f"MCP HTTP loopback null Origin returned {code}, expected 403")
        except Exception as exc:
            errors.append(f"MCP HTTP loopback matrix failed: {exc}")
        finally:
            _stop_proc(loopback_proc)

    port = find_free_port()
    auth_value = secrets.token_hex(16)
    env = dict(
        env_no_token,
        XPD_MCP_AUTH_TOKEN=auth_value,
        XPD_MCP_ALLOWED_HOSTS="remote.example",
        XPD_MCP_ALLOWED_ORIGINS="https://trusted.example:443",
    )
    wildcard_host = str(ipaddress.IPv4Address(0))
    proc = _start_mcp_http(binary, root, (wildcard_host, port), env, errors)
    if proc is None:
        return
    url = f"http://127.0.0.1:{port}/mcp"
    auth_headers = dict(base_headers, Authorization=f"Bearer {auth_value}")
    try:
        code, _ = _http_post_status(url, payload, base_headers)
        if code != 401:
            errors.append(f"MCP HTTP unauthorized POST returned {code}, expected 401")

        code, body = _http_post_status(url, payload, auth_headers)
        if code != 200 or '"2026-07-28"' not in body or '"xpd"' not in body:
            errors.append(f"MCP HTTP authorized loopback POST returned {code}: {body[:160]!r}")

        code, body = _http_post_status(
            url, payload, dict(auth_headers, Host=f"remote.example:{port}")
        )
        if code != 200 or '"2026-07-28"' not in body:
            errors.append(
                f"MCP HTTP wildcard+token allowed non-loopback Host returned {code}, expected 200: {body[:160]!r}"
            )

        code, _ = _http_post_status(url, payload, dict(auth_headers, Host="evil.example"))
        if code != 403:
            errors.append(f"MCP HTTP wildcard+token spoofed Host returned {code}, expected 403")

        code, _ = _http_post_status(url, payload, dict(auth_headers, Origin="https://evil.example"))
        if code != 403:
            errors.append(f"MCP HTTP wildcard+token foreign Origin returned {code}, expected 403")

        code, body = _http_post_status(
            url,
            payload,
            dict(
                auth_headers,
                Host=f"remote.example:{port}",
                Origin="https://trusted.example",
            ),
        )
        if code != 200 or '"2026-07-28"' not in body:
            errors.append(
                f"MCP HTTP wildcard+token allowed Origin returned {code}, expected 200: {body[:160]!r}"
            )
    except Exception as exc:
        errors.append(f"MCP HTTP check failed: {exc}")
    finally:
        _stop_proc(proc)


def check_mcp_catalog_mtime(binary: str, errors: list[str]) -> None:
    with tempfile.TemporaryDirectory(prefix="xpd-mcp-mtime-") as tmp:
        root = pathlib.Path(tmp)
        rules_dir = root / "local-rules"
        rules_dir.mkdir()
        (root / "sgconfig.yml").write_text("ruleDirs:\n  - local-rules\n", encoding="utf-8")
        rule_file = rules_dir / "custom-check.yml"
        rule_file.write_text(
            "id: custom-check\nlanguage: Python\nseverity: warning\nmessage: mtime-v1\nrule:\n  pattern: foo()\n",
            encoding="utf-8",
        )
        env = os.environ.copy()
        env.pop("XPD_MCP_ROOT", None)
        env.pop("XPD_MCP_USE_CLIENT_ROOTS", None)
        client = McpClient([binary, "mcp", "--root", str(root)], root, env)
        try:
            first = client.call("resources/read", {"uri": "xpd://rules"})
            first_text = first.get("result", {}).get("contents", [{}])[0].get("text", "")
            if "mtime-v1" not in first_text:
                errors.append("MCP catalog missing local rule message mtime-v1")
                return
            rule_file.write_text(
                "id: custom-check\nlanguage: Python\nseverity: warning\nmessage: mtime-v2-updated\nrule:\n  pattern: foo()\n",
                encoding="utf-8",
            )
            second = client.call("resources/read", {"uri": "xpd://rules"})
            second_text = second.get("result", {}).get("contents", [{}])[0].get("text", "")
            if "mtime-v2-updated" not in second_text:
                errors.append("MCP catalog did not invalidate cache after local rule edit")
        except Exception as exc:
            errors.append(f"MCP catalog mtime check failed: {exc}")
        finally:
            client.close()


def _run_mcp_subcheck(binary_path: str, fn) -> list[str]:
    sub_errors: list[str] = []
    with tempfile.TemporaryDirectory(prefix="xpd-mcp-gate-") as tmp:
        root = pathlib.Path(tmp)
        sample = root / "sample.py"
        sample.write_text(
            "import pandas as pd\ndf = pd.DataFrame({'a': [1, 2]})\ntotal = df['a'].sum()\n",
            encoding="utf-8",
        )
        fn(binary_path, root, sub_errors)
    return sub_errors


def _run_standalone_subcheck(binary_path: str, fn) -> list[str]:
    sub_errors: list[str] = []
    fn(binary_path, sub_errors)
    return sub_errors


def main() -> int:
    drop_git_environment()
    default_xpd = (
        pathlib.Path(os.environ.get("CARGO_TARGET_DIR") or (ROOT / "target")) / "debug/xpd"
    )
    binary = str(pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else default_xpd).resolve())
    errors: list[str] = []
    with ThreadPoolExecutor(max_workers=6) as pool:
        futures = [
            pool.submit(_run_standalone_subcheck, binary, check_lsp),
            pool.submit(_run_mcp_subcheck, binary, check_mcp_stdio),
            pool.submit(_run_mcp_subcheck, binary, check_mcp_legacy_compat),
            pool.submit(_run_mcp_subcheck, binary, check_mcp_mrtr_roots),
            pool.submit(_run_standalone_subcheck, binary, check_mcp_catalog_mtime),
            pool.submit(_run_mcp_subcheck, binary, check_mcp_http),
        ]
        for fut in futures:
            errors.extend(fut.result())
    for error in errors:
        print(f"protocol surfaces: {error}", file=sys.stderr)
    print(f"protocol surfaces: LSP + MCP ({len(EXPECTED_MCP_TOOLS)} tools), {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
