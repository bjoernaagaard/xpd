# Gap: invokes live xpd MCP tool calls over stdio to capture reference outputs for Fumadocs; Fumadocs has no built-in MCP runner.
# Upstream: https://github.com/fuma-nama/fumadocs
"""Makes the tool calls that the MCP reference shows as examples, and prints their answers as JSON."""

import json
import sys
from pathlib import Path
from typing import TypedDict

from mcp_server import StdioMcpClient


class Call(TypedDict):
    root: str
    tool: str
    arguments: dict[str, object]


class Answer(TypedDict):
    text: str
    failed: bool


def serve() -> None:
    with StdioMcpClient() as client:
        for line in sys.stdin:
            if not line.strip():
                continue
            call: Call = json.loads(line)
            text, failed = client.call_tool_with_root(
                call["tool"], call["arguments"], Path(call["root"])
            )
            sys.stdout.write(f"{json.dumps(Answer(text=text, failed=failed))}\n")
            sys.stdout.flush()


def main() -> None:
    serve()


if __name__ == "__main__":
    main()
