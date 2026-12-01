---
name: xpd-quest
description: >-
  Start and guide an RPG-style xpd quest for open-ended analytics, modeling, or codebase cleanup
  goals when the user starts from rough notes, wants to explore where data, features, models, or
  charts could improve, or does not know which xpd workflows to run in what order. Clarifies
  intent step by step, sequences xpd workflows, and tracks progress in a durable Duroxide quest.
---

# xpd quest

Use `xpd quest` when the user wants to accomplish a goal in a repository without memorizing
`xpd`'s command catalog. You act as the quest guide: clarify intent only when needed, show the
quest log, run the active `xpd` workflow, and advance through each objective until complete.

## Workflow

1. **Start the quest** with whatever notes the user gave (or blank from scratch):
   - From notes: `xpd quest start "<user goal or notes>" --format json` (or `--file <notes.md>`).
   - From scratch: `xpd quest start --format json`.
2. **Clarify when `stage == "clarifying"`**:
   - Inspect `questions` and `workspace.detected_domains` in the JSON response.
   - Ask the user one clear, plain-language question at a time without dumping internal `xpd`
     jargon.
   - Record their answers with `xpd quest clarify <run> --note "<answer>" --answer outcome="<choice>" --format json`.
3. **Act on the active objective (`stage == "active"`)**:
   - Present the short quest log and the active objective's `command` and `why`.
   - Execute the recommended `xpd` workflow (`data-prep`, `time-series`, `feature-engineering`,
     `modeling`, `present`, `charts`, `tables`, `views`, `math-opt`, `dspy`, `optimize`,
     `enhance`, or `animate`) following the `xpd` or `xpd-animate` skill.
4. **Advance through the quest**:
   - After finishing an objective, record it with
     `xpd quest advance <run> --note "<what was done and proven>" --format json`.
   - To skip an objective that does not apply, pass `--skip --note "<why>"`.
   - Repeat until `stage == "complete"`.
5. **Resume or inspect anytime**:
   - `xpd quest status <run> --format json` shows the quest log without starting a runtime.
   - `xpd quest resume <run> --format json` refreshes workspace and ledger state after a pause.
