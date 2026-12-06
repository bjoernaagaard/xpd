"""The JSON that the xpd binary prints, parsed at the boundary where the server reads it."""

from enum import StrEnum, auto
from typing import Literal

from pydantic import BaseModel, ConfigDict, Field, computed_field


class ToolName(StrEnum):
    """Public MCP tool names shared by registration and workflow instructions."""

    DISCOVERY_GATE = auto()
    FIX_PLAN = auto()
    FIX_APPLY_PLAN = auto()


Severity = Literal["error", "warning", "info", "hint"]
FixSafety = Literal["safe", "unsafe"]


class Output(BaseModel):
    """A shape the binary owns, so a field it adds later is kept, not refused."""

    model_config = ConfigDict(extra="allow", frozen=True, serialize_by_alias=True)


class RuleSummary(Output):
    """One rule or package check of `xpd catalog`, without its documentation."""

    package: str = Field(description="Module name of the pack, such as pandas or sklearn.")
    rule: str
    severity: Severity
    message: str
    fix: FixSafety | None
    since: str | None = Field(description="The first library version the rule applies to.")
    url: str | None = Field(description="The rule documentation URL, when supplied.")


class Rule(RuleSummary):
    """One rule with its documentation, which has examples and notes."""

    doc: str | None = Field(description="The rule's documentation as Markdown.")


class SkillFile(Output):
    path: str = Field(description="Path below the skill folder, such as SKILL.md.")
    text: str


class SkillSource(Output):
    """One agent skill that ships with xpd, with every file of its folder."""

    name: str
    files: list[SkillFile]


class PlanHole(Output):
    """One typed decision slot required by a parameterized fix plan."""

    name: str
    kind: str
    choices: list[str] = Field(default_factory=list)
    default: object | None = None


class PlanEntry(Output):
    """One parameterized fix plan extracted by `xpd check --plan`."""

    plan_id: str
    kind: str
    rule: str
    file: str
    file_sha256: str
    line: int
    column: int
    message: str
    holes: list[PlanHole] = Field(default_factory=list)
    evidence: object = None
    candidates: list[object] = Field(default_factory=list)


class PlanBundle(Output):
    """Output of `xpd check --plan --format json`."""

    root: str
    total_plans: int
    plans: list[PlanEntry] = Field(default_factory=list)


class PlanAnswer(BaseModel):
    """One caller-supplied answer filling a fix plan's holes."""

    model_config = ConfigDict(frozen=True)

    plan_id: str
    params: dict[str, object]
    file_sha256: str | None = None


class ApplyPlanReport(Output):
    """Output of `xpd check --apply-plan - --format json`."""

    applied: int
    files_changed: int
    moved: list[tuple[str, str]] = Field(default_factory=list)


Stage = Literal["discovery"]
Evidence = Literal["api", "source"]


class Written(BaseModel):
    """A shape written by callers. Unknown fields are preserved."""

    model_config = ConfigDict(extra="allow", frozen=True)


PARAMETERS_WRITTEN = (
    "The parameter list as the source writes it: each parameter with its type annotation and "
    "default, and a * or / that stands alone between parameters. A stub file writes ... for a "
    "default, which says only that the parameter is optional."
)


class ApiMember(Output):
    name: str
    parameters: list[str]
    parameters_written: list[str] = Field(default_factory=list, description=PARAMETERS_WRITTEN)
    summary: str
    property: bool = Field(default=False, description="The member is read and not called.")


class DiscoveryEntry(Output):
    kind: str
    package: str
    name: str
    callable: Literal["class", "function", "ufunc", "method", "property"] | None
    parameters: list[str]
    parameters_written: list[str] = Field(default_factory=list, description=PARAMETERS_WRITTEN)
    summary: str
    members: list[ApiMember]
    rules: list[str]

    @computed_field
    @property
    def signature(self) -> str | None:
        """Return indexed parameter names. `parameters_written` has the defaults and kinds."""
        if self.kind != "symbol" or self.callable in {None, "property"}:
            return None
        return f"{self.name}({', '.join(self.parameters)})"


class DiscoveryMatches(Output):
    """Candidates ranked within each kind, including entries read via `xpd find --exact`."""

    symbols: list[DiscoveryEntry] = Field(default_factory=list)
    rules: list[DiscoveryEntry] = Field(default_factory=list)
    recipes: list[DiscoveryEntry] = Field(default_factory=list)

    def entries(self) -> list[DiscoveryEntry]:
        return [*self.symbols, *self.rules, *self.recipes]


class DiscoveryQuestion(Written):
    """The question that the agent asked find."""

    task: str = Field(min_length=1, description="The task, as it was given to find.")


class DiscoveryChoice(Written):
    """The candidate that the agent chose, and why."""

    name: str = Field(description="The selected candidate's exact name.", min_length=1)
    reason: str = Field(min_length=1, description="Why this candidate fits the task.")
    symbols: list[str] = Field(
        min_length=1,
        description="Indexed callable symbols the code must call, including a recipe's symbols.",
    )


class Discovery(Written):
    question: DiscoveryQuestion
    candidates: DiscoveryMatches
    choice: DiscoveryChoice


class Gate(BaseModel):
    """One requirement checked against source and index evidence."""

    model_config = ConfigDict(frozen=True)

    name: str
    stage: Stage
    evidence: list[Evidence] = Field(description="The tools whose results decide the gate.")
    passed: bool
    detail: str = Field(description="What was found, or each reason the gate failed.")


class DiscoveryProof(BaseModel):
    model_config = ConfigDict(frozen=True)

    discovery: Discovery
    paths: list[str]
    gate: Gate
