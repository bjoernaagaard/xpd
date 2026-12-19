---
name: delete-comment
description: Remove or migrate a code comment in xpd, where the comment lint rejects every ordinary comment.
metadata:
  internal: true
---

In Codex on this host, invoke `$xpd:delete-comment`. Run from the repository root.

xpd keeps no ordinary comment. `uv run tools/comments.py lint` runs as the `comments` prek hook before each commit and in CI, and it fails on each comment that no tool or reader requires. There is no list of allowed exceptions.

1. Run `uv run tools/comments.py queue` for the files that hold an ordinary comment, with the count for each. `uv run tools/comments.py scan` prints every comment as a JSON line with its file, line, text and protected consumer.
   For inspection, report counts and locations only. Keep sensitive scan text local. Confirm this is xpd before editing.
2. Decide for each comment. Delete a tautology and verified obsolete text. Text that tells a user what a rule reports belongs in the rule's `.md` page when the page lacks it. For a decision find its topic under `docs/decisions/`, record the reason and consequences once, then remove the migrated text. For a workaround search open and closed issues in `dynd/xpd`, and reuse the issue or file one with its trigger, impact and retirement condition. Trace a safety or ordering warning to its enforcement before removing it.
3. Keep warnings without proven enforcement. For partial scope edit only reviewed lines. Only after every ordinary comment in the file is approved for removal and migrations are complete, remove with `uv run tools/comments.py strip FILE`, which deletes every ordinary comment in the file and prints each one as a JSON line. Read the printed text before you move on, because it is the only copy outside Git.
4. Run `uvx prek run comments --all-files`, then `uvx prek run --all-files`.

Protected forms stay: Rust documentation attributes, a `// SAFETY:` reason on an unsafe operation, JSDoc on an exported declaration, `# xpd:` expectations in `samples/`, tool directives without a rationale, license and copyright notices, interpreter directives, PEP 723 script metadata, TOML schema directives, and the version beside a pinned GitHub action. For a required form the checker does not recognize, add its narrow grammar to `protection` in `tools/comments.py` with the consumer as evidence. Prove that the required form passes and that adjacent ordinary prose still fails.

The scanner covers Rust, Python, JavaScript, TypeScript, TOML, YAML, SVG and Git ignore files. It skips generated rule snapshots, legal texts, dependency locks, indexes, plain data, Markdown and MDX documentation. Embedded program strings and fenced examples belong to their host documents. JSON does not have a comment production.
