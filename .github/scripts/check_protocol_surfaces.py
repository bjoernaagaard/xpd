"""Drive real stdio JSON-RPC against `xpd lsp` and `xpd mcp`."""

import json
import os
import pathlib
import select
import subprocess
import sys
import tempfile
import time

from _gate_lib import drop_git_environment

ROOT = pathlib.Path(__file__).resolve().parents[2]
EXPECTED_MCP_TOOLS = {
    "discovery_gate",
    "fix_plan",
    "fix_apply_plan",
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

    def request(self, method: str, params: object | None = None) -> int:
        req_id = self.next_id
        self.next_id += 1
        msg: dict[str, object] = {"jsonrpc": "2.0", "id": req_id, "method": method}
        if params is not None:
            msg["params"] = params
        self.send(msg)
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


def prepare_mcp_launcher(
    binary: str, launcher_dir: pathlib.Path
) -> tuple[list[str], dict[str, str]]:
    venv_dir = launcher_dir / "venv"
    subprocess.run(
        ["uv", "venv", "--quiet", str(venv_dir)],
        check=True,
        capture_output=True,
        text=True,
        timeout=30.0,
    )
    venv_python = venv_dir / "bin" / "python"
    subprocess.run(
        [
            "uv",
            "pip",
            "install",
            "--quiet",
            "--python",
            str(venv_python),
            "fastmcp~=4.2.0",
            "pyyaml>=6",
        ],
        check=True,
        capture_output=True,
        text=True,
        timeout=60.0,
    )
    launcher_bin = venv_dir / "bin" / "xpd"
    os.link(binary, launcher_bin)
    env = os.environ.copy()
    python_src = str(ROOT / "python")
    existing_pp = env.get("PYTHONPATH", "")
    env["PYTHONPATH"] = f"{python_src}:{existing_pp}" if existing_pp else python_src
    return [str(launcher_bin), "mcp"], env


def check_mcp(binary: str, errors: list[str]) -> None:
    bare = subprocess.run(
        [binary, "mcp"],
        capture_output=True,
        text=True,
        timeout=10.0,
        check=False,
    )
    if bare.returncode != 2:
        errors.append(
            f"`xpd mcp` without sibling fastmcp python exited {bare.returncode}, expected 2"
        )

    binary_path = pathlib.Path(binary).resolve()
    with (
        tempfile.TemporaryDirectory(prefix="xpd-mcp-gate-") as tmp,
        tempfile.TemporaryDirectory(prefix=".xpd-mcp-launcher-", dir=binary_path.parent) as ltmp,
    ):
        root = pathlib.Path(tmp)
        sample = root / "sample.py"
        sample.write_text(
            "import pandas as pd\ndf = pd.DataFrame({'a': [1, 2]})\ntotal = df['a'].sum()\n",
            encoding="utf-8",
        )
        cmd, env = prepare_mcp_launcher(str(binary_path), pathlib.Path(ltmp))
        cmd.extend(["--root", str(root)])
        client = McpClient(cmd, root, env)
        try:
            init_id = client.request(
                "initialize",
                {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": {"name": "xpd-protocol-gate", "version": "1.0"},
                },
            )
            init_resp = client.wait_for_response(init_id, timeout=30.0)
            if "error" in init_resp:
                errors.append(f"MCP initialize failed: {init_resp['error']}")
                return
            server_name = init_resp.get("result", {}).get("serverInfo", {}).get("name")
            if server_name != "xpd":
                errors.append(f"MCP initialize serverInfo.name={server_name!r}, expected 'xpd'")

            client.notify("notifications/initialized")

            list_id = client.request("tools/list", {})
            list_resp = client.wait_for_response(list_id)
            tool_map = {t["name"]: t for t in list_resp.get("result", {}).get("tools", [])}
            tools = set(tool_map)
            if tools != EXPECTED_MCP_TOOLS:
                errors.append(
                    f"MCP tools/list mismatch: got {sorted(tools)}, expected {sorted(EXPECTED_MCP_TOOLS)}"
                )
            apply_ann = tool_map.get("fix_apply_plan", {}).get("annotations") or {}
            if (
                apply_ann.get("openWorldHint") is not False
                or apply_ann.get("destructiveHint") is not False
            ):
                errors.append(
                    f"MCP fix_apply_plan annotations must be local/non-destructive: {apply_ann!r}"
                )

            valid_calls: list[tuple[str, dict]] = [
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
            for tool_name, arguments in valid_calls:
                call_id = client.request("tools/call", {"name": tool_name, "arguments": arguments})
                resp = client.wait_for_response(call_id, timeout=20.0)
                if is_mcp_error(resp):
                    errors.append(f"MCP valid call `{tool_name}` failed: {resp}")

            malformed_calls: list[tuple[str, dict, str]] = [
                ("fix_plan", {"paths": 123}, "validation error"),
                ("fix_apply_plan", {"paths": ["sample.py"]}, "validation error"),
                ("discovery_gate", {"paths": ["sample.py"]}, "validation error"),
            ]
            for tool_name, arguments, expected_phrase in malformed_calls:
                call_id = client.request("tools/call", {"name": tool_name, "arguments": arguments})
                resp = client.wait_for_response(call_id, timeout=15.0)
                if not is_mcp_error(resp):
                    errors.append(
                        f"MCP malformed call `{tool_name}` unexpectedly succeeded: {resp}"
                    )
                elif expected_phrase.lower() not in mcp_error_text(resp).lower():
                    errors.append(
                        f"MCP malformed call `{tool_name}` error lacked `{expected_phrase}`: {mcp_error_text(resp)!r}"
                    )

            unknown_id = client.request("tools/call", {"name": "xpd_unknown_tool", "arguments": {}})
            unknown_resp = client.wait_for_response(unknown_id)
            if not is_mcp_error(unknown_resp):
                errors.append(f"MCP unknown tool call unexpectedly succeeded: {unknown_resp}")
            elif "unknown tool" not in mcp_error_text(unknown_resp).lower():
                errors.append(
                    f"MCP unknown tool error lacked 'unknown tool': {mcp_error_text(unknown_resp)!r}"
                )

            client.close()
        except Exception as exc:
            client.close()
            errors.append(f"MCP session failed: {exc}")


def main() -> int:
    drop_git_environment()
    default_xpd = (
        pathlib.Path(os.environ.get("CARGO_TARGET_DIR") or (ROOT / "target")) / "debug/xpd"
    )
    binary = str(pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else default_xpd).resolve())
    errors: list[str] = []
    check_lsp(binary, errors)
    check_mcp(binary, errors)
    for error in errors:
        print(f"protocol surfaces: {error}", file=sys.stderr)
    print(f"protocol surfaces: LSP + MCP ({len(EXPECTED_MCP_TOOLS)} tools), {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
