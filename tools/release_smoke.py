# Gap: drives the installed wheel's CLI and MCP server (server/discover, tools/list, a fix_plan call) on the 2026-07-28 stateless protocol; the MCP Inspector CLI does not speak that protocol revision.
# Upstream: https://github.com/modelcontextprotocol/inspector
"""Smoke-test an installed xpd wheel: lint a sample, then discover, list and call MCP tools."""

import json
import os
import pathlib
import subprocess
import sys

META = {
    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
    "io.modelcontextprotocol/clientInfo": {"name": "xpd-protocol-gate", "version": "1.0"},
    "io.modelcontextprotocol/clientCapabilities": {
        "extensions": {"io.modelcontextprotocol/tasks": {}},
        "roots": {},
    },
}


def require(condition, detail):
    if not condition:
        sys.exit(f"release smoke failed: {detail}")


class McpClient:
    def __init__(self, cmd, cwd, env):
        self.proc = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=cwd,
            env=env,
        )
        self.next_id = 1

    def call(self, method, params=None):
        req_id = self.next_id
        self.next_id += 1
        payload = dict(params or {})
        payload["_meta"] = META
        self.proc.stdin.write(
            (
                json.dumps({"jsonrpc": "2.0", "id": req_id, "method": method, "params": payload})
                + "\n"
            ).encode()
        )
        self.proc.stdin.flush()
        while True:
            line = self.proc.stdout.readline()
            if not line:
                raise EOFError("MCP stdout closed unexpectedly")
            msg = json.loads(line)
            if msg.get("id") == req_id and ("result" in msg or "error" in msg):
                return msg

    def close(self):
        if self.proc.stdin and not self.proc.stdin.closed:
            self.proc.stdin.close()
        try:
            return self.proc.wait(timeout=10)
        finally:
            if self.proc.poll() is None:
                self.proc.kill()
                self.proc.wait(timeout=5)


subprocess.run(["xpd", "check", "samples/good.py", "--format", "text"], check=True)
client = McpClient(["xpd", "mcp", "--root", "."], pathlib.Path.cwd(), dict(os.environ))
try:
    disc = client.call("server/discover")["result"]
    require(disc["_meta"]["io.modelcontextprotocol/serverInfo"]["name"] == "xpd", disc)
    require("2026-07-28" in disc["supportedVersions"], disc)
    tools = client.call("tools/list")["result"]["tools"]
    require(any(tool["name"] == "fix_plan" for tool in tools), tools)
    result = client.call(
        "tools/call", {"name": "fix_plan", "arguments": {"paths": ["samples/good.py"]}}
    )["result"]
    require(not result.get("isError"), result)
    require("structuredContent" in result, result)
finally:
    status = client.close()
sys.exit(status)
