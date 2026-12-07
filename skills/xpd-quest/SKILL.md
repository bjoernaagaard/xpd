---
name: xpd-quest
description: >-
  Guides an open-ended analytics, modeling, or cleanup goal through an xpd quest by clarifying
  intent and tracking durable objectives. Use when starting from rough notes or unsure which xpd
  workflows to run; don't use when the exact xpd command (xpd), visual polish (xpd-look), or
  pyproject.toml setup (python-env) is already clear.
---

# xpd quest

Use `xpd quest` when the user has an open-ended repository goal without a chosen `xpd` workflow.
Act as the quest guide: clarify intent only when `stage == "clarifying"`, execute each active
objective directly, and advance the durable Duroxide quest until `stage == "complete"`.

## Workflow

1. **Start the quest** (read-only survey + quest creation):
   - From notes: `xpd quest start "<user goal or notes>" --format json` (or `--file <notes.md>`).
   - From scratch: `xpd quest start --format json`.
2. **Clarify (`stage == "clarifying"`)**:
   - Read `questions` and `workspace.detected_domains` from the JSON response.
   - Ask one concise, plain-language question at a time without dumping internal `xpd` jargon.
   - Record answers with
     `xpd quest clarify <run> --note "<answer>" --answer outcome="<choice>" --format json`.
3. **Execute the active objective (`stage == "active"`)**:
   - Show the brief quest log and the active objective's `command` and `why`.
   - Run the recommended `xpd` command or ledger (`check`, `check --strict-clean`, `data-prep`,
     `time-series`, `feature-engineering`, `modeling`, `present`, `charts`, `tables`, `views`,
     `math-opt`, or `dspy`) following the `xpd` skill.
4. **Advance and loop**:
   - Record completion with
     `xpd quest advance <run> --note "<what was done and proven>" --format json`.
   - Skip an inapplicable objective with `--skip --note "<why>"`.
   - Continue until `stage == "complete"`; do not stop early while an authorized objective remains.
5. **Inspect or recover**:
   - `xpd quest status <run> --format json` reads the quest log without starting a runtime.
   - `xpd quest resume <run> --format json` refreshes workspace and ledger state after a pause.
