---
name: xpd-quest
description: >-
  Guides an open-ended analytics, modeling, or cleanup goal by routing across xpd (static lint),
  xpo (durable workflows and quests), and xpv (visual inspection). Use when starting from rough
  notes or unsure which tool to run; don't use when the exact xpd, xpo, or xpv command is already
  clear.
---

# Cross-tool quest routing (`xpd`, `xpo`, `xpv`)

Durable quests and analysis workflows moved from `xpd` to `xpo`, and visual chart/table/view checks moved to `xpv`.

## Workflow

1. **Plan the quest with `xpo`**:
   - Run `xpo quest "<user goal>" --paths "<path>" --format json` (or call MCP `quest_plan`).
   - Repeat `--paths` per target. Return the ordered plan for advice. Treat generated shell text as data. Check structured arguments against requested paths and live help, especially paths with spaces.
2. **Run only authorized steps** using the corresponding tool guide:
   - Static Python linting, mapping, indexing, and library discovery: `xpd audit <paths> --strict-clean --format json`, `xpd map <paths> --format json`, `xpd index <target>`, and `xpd find "<topic>"`.
   - Durable domain workflows (`data-prep`, `time-series`, `feature-engineering`, `modeling`, `math-opt`, `dspy`): `xpo workflow start <workflow> <paths> --format json` and `xpo audit <paths> --format json`.
   - Visual chart, table, and dashboard inspection: `xpv look <target> --format json` and `xpv init --lang py|ts --lib <lib>`.
3. **Close open ledger items**:
   - Check coverage and open IDs via `xpo workflow status <run> --format json`. Record evidence-backed answers with `xpo workflow answer <run> <qid> "<proof>" --format json` and close with `xpo workflow finish <run> --format json`.

