# Keep the reasons for project configuration in one record

Status. Accepted.

`.cargo/config.toml` sets `GGML_METAL = "OFF"`. llama.cpp runs the embedding model on the processor. Its Metal backend needs clang's runtime library on macOS, which rustc does not link, and llama-cpp-sys-2 forwards `GGML_` variables to CMake so that a build can switch such a backend off.

`clippy.toml` holds the Clippy settings that the `[lints]` table of `Cargo.toml` cannot hold. It flags any function with a bool parameter, not only functions with four or more, because a bool argument is unreadable at the call site and cannot grow a third mode. Use a two-variant enum or two methods instead.

`deny.toml` is the cargo-deny policy that lefthook runs before every push. It allows permissive licenses only, so read a license's terms before adding it. The unmodified `option-ext` dependency comes from ast-grep's project-directory support, and its license and complete source archive ship under `licenses/` to satisfy the source-availability requirement of the MPL. libcst, which checks that a fixed file is still valid Python, holds parts of CPython under the permissive PSF license, and its license file ships as `licenses/libcst-LICENSE`.

`build.rs` names whole directories to Cargo, which rescans a directory for changes to any file inside it. In a pack page, a list item that is a bare rule id puts the rule in the group of the heading above.

`mise.toml` pins uv because the Starlight build starts the MCP server with uv to list its tools for the reference. The `docs` task builds the site in `website/` into `site/`, the folder that GitHub Pages publishes, from the rule catalog, the command tree and the MCP server of the xpd it builds. The `wheels` task builds the wheels this machine can build, to try a build before a release. zig cross-compiles the C and C++ code of tree-sitter and llama.cpp for Linux. llama.cpp links Apple's frameworks on macOS, which only a Mac has, and it does not link for Windows with zig, so GitHub's Windows runner builds that wheel with MSVC. The task adds the Rust targets it needs, so CI and other tasks skip downloading them.

`process-compose.yaml` runs the `docs-preview` process, which builds the site the way `mise run docs` does and serves the static export at `http://localhost:4321/`. Start it detached with `process-compose up -D -p 8083`, inspect it with `process-compose process list -p 8083`, and stop it with `process-compose down -p 8083`. From another machine, forward the port first with `ssh -N -L 4321:localhost:4321 homelab`.

`pyproject.toml` installs the `xpd` Python package with the wheel, because that package holds the MCP server, which reads `sgconfig.yml` and `xpd.yml` to learn which rule files a project has. Ruff selects every rule and ignores `D` for docstrings, `COM812` and `ISC001` because they clash with the formatter, and `CPY` because the files carry no copyright headers.

Consequences. `.gitignore` keeps out the built site, the local Python environment, the untracked `research/` notes and benchmarks, the model and contract that `samples/pipeline/train.py` writes, the site's dependencies and generated types, and the rule, pack, command and MCP pages that the site scripts write.

Evidence. See `.cargo/config.toml`, `clippy.toml`, `deny.toml`, `build.rs`, `mise.toml`, `process-compose.yaml`, `pyproject.toml` and `.gitignore`.
