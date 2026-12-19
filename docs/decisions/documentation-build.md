# Build documentation from xpd and preserve incoming links

Status. Accepted.

The docs build reads rules, commands and MCP definitions from the xpd binary and server it builds. The rule catalog comes from `xpd catalog --builtin --format json`, so the site uses the same rule text as an installed binary. The MCP listing uses an empty project root to exclude rules from the checkout. The example server forwards `XPD_BIN` and `PYTHONPATH` because its stdio transport uses a minimal environment by default. When an example supplies no fixed root, `XPD_MCP_USE_CLIENT_ROOTS` asks the client for its roots.

The reference build uses Python 3.14 for a common build interpreter with the global interpreter lock. Normal builds pin libraries that the examples import, so upgrades do not change output unexpectedly. The pre-release run in `docs/releasing.md` sets `XPD_NEWEST_LIBRARIES` to remove those pins and surface output changes after a library release.

Consequences. The old mdBook paths remain valid for released xpd versions, editors and bookmarks. A URL fragment never reaches the host, so the static replacement page reads it in the browser and opens the corresponding new page. An unknown fragment opens the new chapter page.

Evidence. See `website/scripts/reference.mjs`, `website/scripts/mcp_listing.py`, `website/scripts/mcp_server.py`, `website/scripts/rules.mjs`, `website/src/legacy.mjs` and the `docs` job in `.github/workflows/ci.yml`.
