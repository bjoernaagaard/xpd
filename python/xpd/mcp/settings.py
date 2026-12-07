"""The server's settings, from flags or else from the environment, so no wrapper is needed."""

import argparse
import ipaddress
import os
from collections.abc import Sequence
from pathlib import Path
from typing import Literal, NamedTuple, TypedDict

import fastmcp

Transport = Literal["stdio", "http"]
EffectiveTransport = Literal["stdio", "http", "sse", "streamable-http"]


class TransportOptions(TypedDict, total=False):
    host: str
    port: int


def is_loopback_host(host: str) -> bool:
    cleaned = host.strip().strip("[]").lower()
    if cleaned == "localhost":
        return True
    try:
        return ipaddress.ip_address(cleaned).is_loopback
    except ValueError:
        return False


def default_root() -> Path | None:
    """`XPD_MCP_ROOT`, else `None` when `XPD_MCP_USE_CLIENT_ROOTS` is set so each call reads the
    client's MCP roots, else the working directory."""
    if named := os.environ.get("XPD_MCP_ROOT"):
        return Path(named)
    return None if os.environ.get("XPD_MCP_USE_CLIENT_ROOTS") else Path.cwd()


class Settings(NamedTuple):
    """`transport`, `host` and `port` stay `None` unless a flag sets them, so FastMCP's own
    FASTMCP_TRANSPORT, FASTMCP_HOST and FASTMCP_PORT apply, with stdio on 127.0.0.1:8000."""

    root: Path | None
    transport: Transport | None = None
    host: str | None = None
    port: int | None = None
    auth_token: str | None = None

    @classmethod
    def from_env(cls) -> "Settings":
        token = os.environ.get("XPD_MCP_AUTH_TOKEN") or None
        return cls(
            root=default_root(),
            auth_token=token,
        )

    @classmethod
    def from_args(cls, argv: Sequence[str] | None = None) -> "Settings":
        env = cls.from_env()
        parser = argparse.ArgumentParser(
            prog="xpd mcp",
            description="The xpd MCP server. It serves stdio unless --transport says otherwise.",
        )
        parser.add_argument(
            "--root",
            type=Path,
            default=env.root,
            help="The project root. Every path a tool gets must be inside it. "
            "Default: XPD_MCP_ROOT, else the client's MCP roots when "
            "XPD_MCP_USE_CLIENT_ROOTS is set, else the working directory.",
        )
        parser.add_argument(
            "--transport",
            choices=["stdio", "http"],
            help="Default: FASTMCP_TRANSPORT, else stdio.",
        )
        parser.add_argument(
            "--host", help="Address to bind for http. Default: FASTMCP_HOST, else 127.0.0.1."
        )
        parser.add_argument(
            "--port", type=int, help="Port for http. Default: FASTMCP_PORT, else 8000."
        )
        args = parser.parse_args(argv)
        return cls(
            root=args.root,
            transport=args.transport,
            host=args.host,
            port=args.port,
            auth_token=env.auth_token,
        )

    def effective_transport(self) -> EffectiveTransport:
        return self.transport or fastmcp.settings.transport

    def effective_host(self) -> str:
        return self.host or fastmcp.settings.host

    def validate_transport(self) -> tuple[EffectiveTransport, str]:
        transport = self.effective_transport()
        host = self.effective_host()
        if transport != "stdio":
            if self.root is None:
                msg = (
                    "HTTP transport requires a server-selected project root. "
                    "Set --root or XPD_MCP_ROOT."
                )
                raise ValueError(msg)
            if not is_loopback_host(host) and not self.auth_token:
                msg = (
                    f"HTTP transport on non-loopback host {host!r} requires "
                    "XPD_MCP_AUTH_TOKEN to authenticate clients."
                )
                raise ValueError(msg)
        return transport, host

    def transport_options(self) -> TransportOptions:
        options: TransportOptions = {}
        if self.host is not None:
            options["host"] = self.host
        if self.port is not None:
            options["port"] = self.port
        return options
