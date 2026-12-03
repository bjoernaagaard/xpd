import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const root = mkdtempSync(join(tmpdir(), 'xpd-module-ratchet-'));
const config = join(root, 'pyproject.toml');
mkdirSync(join(root, 'src'));
const run = (...args) => {
  const result = spawnSync(process.argv[2] || 'xpd', ['check', '--fail-on', 'warning', '--rule', 'python/module-too-large', ...args], { cwd: join(root, 'src'), encoding: 'utf8' });
  assert.ok([0, 1].includes(result.status), result.stderr);
  return JSON.parse(result.stdout);
};
const failures = [];
try {
  for (const size of [299, 300, 301]) {
    for (const count of [0, 49, 51, 53]) {
      for (const cap of [0, 52]) {
        for (const obsolete of [true, false]) {
          const bodies = count ? ['def transform():', ...Array(count).fill('    pass')] : [];
          const source = [...bodies, ...Array(size - bodies.length).fill('pass')].join('\n');
          writeFileSync(join(root, 'src/demo.py'), source);
          const funcs = [...(cap ? ['transform = 52'] : []), ...(obsolete ? ['obsolete = 51'] : [])];
          const before = "# package\n[tool.xpd.ratchet.'src/demo.py']\nstatements  =  310 # ceiling\n" + (funcs.length ? 'functions = { ' + funcs.join(', ') + ' }\n' : '');
          writeFileSync(config, before);
          const blocked = size <= 300 && count > 50 && !cap;
          const finding = run('demo.py').issues[0];
          assert.equal(finding.fix, blocked ? null : 'safe');
          if (blocked) assert.match(finding.message, /unrecorded oversized functions/);
          run('--fix', '../src/demo.py');
          const after = readFileSync(config, 'utf8');
          if (!blocked && (size > 300 || count > 50)) {
            assert.ok(after.includes('statements  =  ' + size + ' # ceiling'));
            if (cap && count > 50) assert.ok(after.includes('transform = ' + Math.min(cap, count)));
            else assert.ok(!after.includes('transform ='));
            assert.ok(!after.includes('obsolete ='));
          }
          const report = run('demo.py');
          if (blocked ? after !== before || !report.issues.length : after === before || report.issues.length) failures.push({size, count, cap, obsolete});
          run('--fix', 'demo.py');
          assert.equal(readFileSync(config, 'utf8'), after);
        }
      }
    }
  }
  const configText = [
    "# keep this comment", "[tool.other]", "setting = 'value'", "",
    "[tool.xpd.ratchet.'src/a.py']", "statements  =  306 # first",
    "[tool.xpd.ratchet.'src/b.py']", "statements  =  309 # second",
    "[tool.xpd.ratchet.'src/above.py']", "statements = 301",
  ].join('\r\n');
  for (const [name, length] of [['a', 301], ['b', 304], ['above', 302], ['unrecorded', 302]]) {
    writeFileSync(join(root, 'src', name + '.py'), 'pass\n'.repeat(length));
  }
  writeFileSync(config, configText);
  run('--fix', '../src/a.py');
  assert.equal(readFileSync(config, 'utf8'), configText.replace('306', '301'));
  writeFileSync(config, configText);
  run('--fix', 'a.py', 'b.py', 'above.py', 'unrecorded.py');
  assert.equal(readFileSync(config, 'utf8'), configText.replace('306', '301').replace('309', '304'));
  assert.equal(run('a.py', 'b.py').issues.length, 0);
  assert.deepEqual(run('--fix', 'above.py', 'unrecorded.py').issues, run('above.py', 'unrecorded.py').issues);
  writeFileSync(join(root, 'src/demo.py'), 'pass\n');
  const removed = "# comment before header\r\n[tool.xpd.ratchet.'src/demo.py'] # header\n\n# before count\nstatements = 310 # count\r\n[tool.other]\nkey = 'untouched'\r\n";
  writeFileSync(config, removed);
  run('--fix', 'demo.py');
  assert.equal(readFileSync(config, 'utf8'), removed.replace("[tool.xpd.ratchet.'src/demo.py']", '').replace('statements = 310', ''));
  for (const before of [
    "[tool.xpd]\nratchet = { 'src/demo.py' = { statements = 310 }, 'src/b.py' = { statements = 309 } }\n",
    "tool.xpd = { ratchet.'src/demo.py'.statements = 310 }\n",
    "tool.xpd.ratchet.'src/demo.py'.statements = 310\n",
  ]) {
    writeFileSync(config, before);
    run('--fix', 'demo.py');
    assert.equal(run('demo.py').issues.length, 0);
    assert.ok(!readFileSync(config, 'utf8').includes('310'));
  }
  const git = (...args) => {
    const result = spawnSync('git', args, { cwd: root, encoding: 'utf8' });
    assert.equal(result.status, 0, result.stderr);
  };
  writeFileSync(config, configText);
  git('init', '--quiet');
  git('add', 'pyproject.toml');
  git('-c', 'user.name=xpd', '-c', 'user.email=xpd@example.invalid', '-c', 'commit.gpgSign=false', 'commit', '--quiet', '-m', 'Record existing ceilings');
  const changed = configText.replace('306', '311') + "\n[tool.xpd.ratchet.'src/unrecorded.py']\nstatements = 309\n";
  writeFileSync(config, changed);
  const violations = run('--fix', 'a.py', 'unrecorded.py').issues;
  assert.equal(violations.length, 2);
  assert.match(violations[0].message, /raised from 306 to 311/);
  assert.match(violations[1].message, /added to/);
  assert.equal(readFileSync(config, 'utf8'), changed);
  assert.deepEqual(failures, []);
  console.log('Module ratchet fixtures passed');
} finally {
  rmSync(root, { recursive: true, force: true });
}
