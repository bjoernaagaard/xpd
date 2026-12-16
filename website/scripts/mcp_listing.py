# Gap: queries tools/list from the compiled xpd MCP server for Fumadocs reference generation; Fumadocs has no built-in MCP schema extractor.
# Upstream: https://github.com/fuma-nama/fumadocs
"""Prints what the native xpd MCP server lists, as JSON, for the site's MCP reference."""

import json
import os
import subprocess
import sys
import tempfile
from typing import Any

from mcp_server import StdioMcpClient, xpd_binary


def listing(root: str) -> dict[str, Any]:
    with StdioMcpClient(root) as client:
        tools = client.request("tools/list", {}).get("result", {}).get("tools", [])
        resources = client.request("resources/list", {}).get("result", {}).get("resources", [])
        templates = (
            client.request("resources/templates/list", {})
            .get("result", {})
            .get("resourceTemplates", [])
        )
        prompts = client.request("prompts/list", {}).get("result", {}).get("prompts", [])
        return {
            "server": client.server_info,
            "instructions": client.instructions,
            "tools": tools,
            "resources": resources,
            "resource_templates": templates,
            "prompts": prompts,
        }


def main() -> None:
    with tempfile.TemporaryDirectory() as root:
        default = listing(root)
    help_text = subprocess.run(
        [xpd_binary(), "mcp", "--help"],
        capture_output=True,
        text=True,
        check=True,
        env={**os.environ, "COLUMNS": "100"},
    ).stdout
    json.dump({**default, "help": help_text}, sys.stdout)


if __name__ == "__main__":
    main()
