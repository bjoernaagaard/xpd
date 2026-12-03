import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const binary = resolve(process.argv[2]);
const root = mkdtempSync(join(tmpdir(), 'xpd-hook-'));
const cwd = join(root, 'project');
const path = join(cwd, 'example.py');
const source = 'result = combine(0, [\n    value for value in values\n])\n';

function run(args, input) {
  return spawnSync(binary, args, { cwd, input, encoding: 'utf8' });
}

function hook(tool_name, tool_input, hook_event_name = 'PostToolUse') {
  return JSON.stringify({ cwd, hook_event_name, tool_name, tool_input });
}

function antigravity(name, Path) {
  return JSON.stringify({ cwd, hookEventName: 'PostToolUse', result: 'Created file.', toolCall: { id: 'call_1', name, args: { Path } } });
}

function answer(input) {
  const { status, stderr, stdout } = run(['hook'], input);
  assert.equal(status, 0, stderr);
  assert.equal(stderr, '');
  return stdout;
}

try {
  mkdirSync(cwd);
  writeFileSync(join(cwd, 'pyproject.toml'), '[tool.xpd]\nstyle = "strict"\n');
  writeFileSync(path, source);
  writeFileSync(join(cwd, 'clean.py'), 'total = 1\n');
  writeFileSync(join(cwd, 'example.txt'), source);
  writeFileSync(join(root, 'outside.py'), source);
  symlinkSync(join(root, 'outside.py'), join(cwd, 'link.py'));
  const check = run(['check', path, '--fail-on', 'warning', '--format', 'text']);
  assert.equal(check.status, 1, check.stderr);
  const expected = check.stdout.trimEnd();
  assert.match(expected, /comprehension-among-arguments/);
  const command = '*** Begin Patch\n*** Update File: example.py\n@@\n-total = 1\n+' + source.trim().replaceAll('\n', '\n+') + '\n*** End Patch';
  const claudeCodeAndCodex = [hook('Edit', { file_path: path }), hook('Write', { file_path: path }), hook('apply_patch', { command })];
  const grok = ['write', 'search_replace'].map((toolName) =>
    JSON.stringify({ cwd, hookEventName: 'post_tool_use', hook_event_name: 'PostToolUse', toolName, tool_name: toolName, toolInput: { file_path: path }, tool_input: { file_path: path } })
  );
  for (const payload of [...claudeCodeAndCodex, ...grok]) {
    const { hookSpecificOutput } = JSON.parse(answer(payload));
    assert.equal(hookSpecificOutput.hookEventName, 'PostToolUse');
    assert.equal(hookSpecificOutput.additionalContext, expected);
  }
  for (const name of ['write_file', 'edit_file']) {
    const { overwriteResult } = JSON.parse(answer(antigravity(name, path)));
    assert.equal(overwriteResult, 'Created file.\n\n' + expected);
  }
  assert.equal(answer(antigravity('write_file', join(cwd, 'clean.py'))), '');
  assert.equal(answer(antigravity('read_file', path)), '');
  for (const file_path of ['clean.py', 'example.txt', '../outside.py', 'link.py', 'deleted.py']) {
    assert.equal(answer(hook('Write', { file_path })), '');
  }
  for (const input of ['{', '{}', hook('Bash', { file_path: path }), hook('Edit', { file_path: path }, 'Stop')]) {
    assert.equal(answer(input), '');
  }
  assert.equal(answer(JSON.stringify({ cwd: root, hook_event_name: 'PostToolUse', tool_name: 'Edit', tool_input: { file_path: join(root, 'outside.py') } })), '');
  assert.equal(readFileSync(path, 'utf8'), source);
  console.log('Post-edit findings match check. Ignored edits are silent. Edited source is unchanged.');
} finally {
  rmSync(root, { recursive: true, force: true });
}
