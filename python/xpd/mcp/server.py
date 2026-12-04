"""Builds the xpd MCP server from its settings, and runs it."""

from collections.abc import Sequence

from fastmcp import FastMCP
from fastmcp.server.auth import StaticTokenVerifier
from fastmcp.skills import Skill
from fastmcp.skills.provider import SkillCatalogProvider
from fastmcp_tasks import TasksExtension

from xpd.mcp import animation, catalog, discovery, fix_plan, prompts
from xpd.mcp.binary import BUILTIN_RULES, SKILLS, Xpd, find_binary
from xpd.mcp.names import ToolName
from xpd.mcp.root import Project, Root
from xpd.mcp.settings import Settings


def instructions(skill_uris: dict[str, str], *, local: bool) -> str:
    animate = (
        f"- When asked to animate a concept as a video, run `xpd animate guide` and "
        f"`xpd animate catalog` in the shell to compare sibling ManimGX primitives before coding. "
        f"Use `{ToolName.ANIMATE_STATUS}` to check the managed runtime, "
        f"`xpd animate inspect` to check layout and storyboards without encoding video, "
        f"`{ToolName.ANIMATE_RENDER}` with `draft` or `preview` to iterate, and "
        f"`{ToolName.ANIMATE_ARTIFACT}` to inspect the storyboard before the final render.\n"
        if local
        else ""
    )
    return f"""\
xpd lints Python for slow or wrong habits with pandas, NumPy, SciPy, scikit-learn, scikit-lego, \
MAPIE, Category Encoders, linearmodels, arch, pymoo, plotly and Apache Hamilton, profiles data \
files, and checks that a refactor keeps its result. Its commands run in your shell, and this \
server adds what a command cannot do. Every path is relative to the project root.

- Before choosing a library, run `xpd find "<task>"`, then `xpd api <name>` with a returned \
name. `xpd api Class.method` prints a method's parameters with their defaults.
- After you write or change Python, run `xpd check <paths>`. Fix every error. Fix a warning \
unless you can say why the code is right. `xpd check --fix` writes the safe fixes, and \
`xpd api <pack>/<rule>` explains a rule.
- When you make, change or review a chart, in plotly or any other library, run \
`xpd charts <file>` and answer each question of Tufte's book that it prints.
- To make a new chart, table or view, write a spec and run \
`xpd charts create start <spec.json>`, `xpd tables create start` or `xpd views create start`, \
then follow the next command each reply prints.
- For model feature engineering, run `xpd feature-engineering` and follow \
{skill_uris["xpd"]}.
- Before you choose methods for a data file, run `xpd profile <file>`.
- After you refactor data logic, run `xpd equiv <script.py> --since HEAD`. The refactor is done \
when it prints `"equivalent": true`.
- Before and after a refactor of a codebase, run `xpd enhance` (or `xpd enhance untangle`).
- For open-ended goals when you are unsure which workflow fits, run `xpd quest start`.
- To build a model from a data file, follow the `build_pipeline` prompt and call \
`{ToolName.DISCOVERY_GATE}` on the files once the library is chosen.
{animate}- {skill_uris["xpd"]} holds the workflows and style a linter cannot check."""


def build_server(settings: Settings) -> FastMCP:
    transport, _ = settings.validate_transport()
    auth = (
        StaticTokenVerifier(
            tokens={settings.auth_token: {"client_id": "xpd-client", "scopes": ["xpd"]}}
        )
        if transport != "stdio" and settings.auth_token
        else None
    )
    project = Project(Root.at(settings.root) if settings.root else None)
    xpd = Xpd(find_binary())
    fallback_rules = catalog.Catalog(tuple(xpd.run_now(BUILTIN_RULES)))
    skills = []
    for skill in xpd.run_now(SKILLS):
        files = {file.path: file.text for file in skill.files}
        skills.append(Skill.from_files(files))
    skill_uris = {skill.name: str(skill.to_mcp_skill().uri) for skill in skills}
    is_local = transport == "stdio"
    mcp = FastMCP(
        "xpd",
        instructions=instructions(skill_uris, local=is_local),
        version=xpd.version(),
        website_url="https://xpd-docs.aagaardbs.workers.dev/",
        auth=auth,
        providers=[SkillCatalogProvider(skills)],
    )
    mcp.add_extension(TasksExtension())
    discovery.register_discovery(mcp, xpd, project)
    fix_plan.register_fix_plan(mcp, xpd, project)
    catalog.register_catalog(mcp, fallback_rules, xpd, project)
    prompts.register_prompts(mcp, skill_uris["xpd"])
    animation.register_animation(mcp, xpd, project, local=is_local)

    @mcp.resource(
        "xpd://version",
        name="version",
        mime_type="text/plain",
        annotations={"audience": ["user", "assistant"], "priority": 0.2},
    )
    def version() -> str:
        """The version of the xpd binary that this server runs."""
        return mcp.version or ""

    return mcp


def main(argv: Sequence[str] | None = None) -> None:
    settings = Settings.from_args(argv)
    try:
        transport, _ = settings.validate_transport()
    except ValueError as error:
        raise SystemExit(str(error)) from error
    mcp = build_server(settings)
    options = settings.transport_options() if transport != "stdio" else {}
    mcp.run(transport=transport, **options)
