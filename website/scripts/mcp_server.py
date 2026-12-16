# Gap: stdio MCP client helper shared by the Fumadocs MCP doc generator scripts; Fumadocs has no built-in MCP runner.
# Upstream: https://github.com/fuma-nama/fumadocs
"""Launches native `xpd mcp` over stdio for the documentation build scripts."""

import json
import os
import shutil
import subprocess
from pathlib import Path
from typing import Any


def xpd_binary() -> str:
    found = os.environ.get("XPD_BIN") or shutil.which("xpd")
    if not found:
        msg = "XPD_BIN is not set and `xpd` is not on PATH."
        raise RuntimeError(msg)
    return found


class StdioMcpClient:
    """Minimal stdlib JSON-RPC stdio client for native `xpd mcp`."""

    def __init__(self, root: str | None = None, *flags: str) -> None:
        args = [xpd_binary(), "mcp", *(["--root", root] if root is not None else []), *flags]
        env = dict(os.environ)
        if root is None:
            env.pop("XPD_MCP_ROOT", None)
            env["XPD_MCP_USE_CLIENT_ROOTS"] = "1"
        self.proc = subprocess.Popen(
            args,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            env=env,
        )
        self.next_id = 1
        self.server_info: dict[str, Any] | None = None
        self.instructions: str | None = None

    def __enter__(self) -> "StdioMcpClient":
        disc = self.request("server/discover")
        result = disc.get("result") or {}
        self.server_info = (result.get("_meta") or {}).get("io.modelcontextprotocol/serverInfo")
        self.instructions = result.get("instructions")
        return self

    def __exit__(self, *_: object) -> None:
        if self.proc.stdin and not self.proc.stdin.closed:
            self.proc.stdin.close()
        try:
            self.proc.wait(timeout=10)
        finally:
            if self.proc.poll() is None:
                self.proc.kill()
                self.proc.wait(timeout=5)

    def send(self, payload: dict[str, Any]) -> None:
        assert self.proc.stdin is not None
        self.proc.stdin.write(json.dumps(payload) + "\n")
        self.proc.stdin.flush()

    def notify(self, method: str, params: dict[str, Any] | None = None) -> None:
        msg: dict[str, Any] = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            msg["params"] = params
        self.send(msg)

    def request(self, method: str, params: dict[str, Any] | None = None) -> dict[str, Any]:
        assert self.proc.stdout is not None
        req_id = self.next_id
        self.next_id += 1
        payload: dict[str, Any] = dict(params or {})
        payload["_meta"] = {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "xpd-docs", "version": "1.0"},
            "io.modelcontextprotocol/clientCapabilities": {"roots": {}},
        }
        msg: dict[str, Any] = {"jsonrpc": "2.0", "id": req_id, "method": method, "params": payload}
        self.send(msg)
        while True:
            line = self.proc.stdout.readline()
            if not line:
                err = self.proc.stderr.read() if self.proc.stderr else ""
                raise EOFError(f"xpd mcp closed unexpectedly: {err}")
            parsed = json.loads(line)
            if parsed.get("id") == req_id and ("result" in parsed or "error" in parsed):
                return parsed

    def call_tool_with_root(
        self, tool: str, arguments: dict[str, Any], root: Path
    ) -> tuple[str, bool]:
        resp = self.request("tools/call", {"name": tool, "arguments": arguments})
        result = resp.get("result") or {}
        if result.get("resultType") == "input_required":
            resp = self.request(
                "tools/call",
                {
                    "name": tool,
                    "arguments": arguments,
                    "inputResponses": {"project_roots": {"roots": [{"uri": root.as_uri()}]}},
                },
            )
            result = resp.get("result") or {}
        if "error" in resp:
            return str(resp["error"].get("message", "")), True
        parts = result.get("content") or []
        text = "".join(str(part.get("text", "")) for part in parts if isinstance(part, dict))
        return text, bool(result.get("isError"))
