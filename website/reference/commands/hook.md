Read one PostToolUse event from standard input. For Claude Code Edit and Write calls and Codex patches, check the edited Python files in the current project. Return warning and error diagnostics as additional context for the agent.

## Example

A clean edit produces no output.

```console
$ mkdir -p hook-example && touch hook-example/pyproject.toml && echo 'total = 1' > hook-example/clean.py
$ printf '{"hook_event_name":"PostToolUse","cwd":"%s/hook-example","tool_name":"Write","tool_input":{"file_path":"clean.py"}}' "$PWD" | xpd hook
```

## Exit status

The hook exits successfully for findings, clean files, ignored paths and malformed input. It applies no fixes.
