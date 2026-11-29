import { execFileSync, spawn } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

import { parseMarkdown } from '../src/markdown.mjs';
import { MAX_BUFFER } from './exec.mjs';

const scripts = dirname(fileURLToPath(import.meta.url));
const SHOWN_ROOT = '/tmp/project';
const ANY = '...';
const CONSOLE_TIMEOUT_MS = 300_000;

const metaValue = (meta, key) => meta.match(new RegExp(`\\b${key}=(?:"([^"]*)"|(\\S+))`))?.slice(1).find(Boolean);

/** The commands of a console block, each with the output lines that the page shows below it. */
function consoleCases(block) {
  const cases = [];
  for (const line of block.lines) {
    if (line.startsWith('$ ')) cases.push({ command: line.slice(2), shown: [] });
    else if (cases.length) cases.at(-1).shown.push(line);
  }
  return cases;
}

const trimmed = (lines) => {
  const kept = lines.map((line) => line.trimEnd());
  while (kept.length && !kept.at(-1)) kept.pop();
  while (kept.length && !kept[0]) kept.shift();
  return kept;
};

/** Whether `real` matches `shown`, where `ANY` in `shown` matches zero or more elements. */
function sequenceMatches(shown, real, itemMatches) {
  const reach = new Set([0]);
  for (const item of shown) {
    const next = new Set();
    for (const at of reach) {
      if (item === ANY) for (let to = at; to <= real.length; to += 1) next.add(to);
      else if (at < real.length && itemMatches(item, real[at])) next.add(at + 1);
    }
    if (!next.size) return false;
    reach.clear();
    for (const at of next) reach.add(at);
  }
  return reach.has(real.length);
}

/** Whether the real lines are the shown lines, where a shown `...` is any number of real lines. */
const linesMatch = (shown, real) => sequenceMatches(shown, real, (a, b) => a === b);

/** Whether the real value holds what the page shows of it. */
function valueMatches(shown, real) {
  if (shown === ANY) return true;
  if (Array.isArray(shown)) {
    return Array.isArray(real) && sequenceMatches(shown, real, valueMatches);
  }
  if (shown && typeof shown === 'object') {
    return Boolean(real) && typeof real === 'object' && !Array.isArray(real) && Object.entries(shown).every(([key, value]) => key in real && valueMatches(value, real[key]));
  }
  return shown === real;
}

/** What a tool call returned: its JSON, or `{"error": "<message>"}` when the call failed. */
function answerValue(text, failed) {
  if (failed) return { error: text };
  try {
    return JSON.parse(text);
  } catch {
    return text;
  }
}

/**
 * Runs the examples of pages. `xpd` is the binary, `python` the interpreter of an environment
 * that holds the MCP server's dependencies and the libraries that the samples import, and
 * `pythonPath` the folder of the `xpd` Python package.
 */
export function exampleRunner({ repository, xpd, python, pythonPath }) {
  const work = mkdtempSync(join(tmpdir(), 'xpd-examples-'));
  process.on('exit', () => rmSync(work, { recursive: true, force: true }));
  const home = join(work, 'home');
  mkdirSync(home);
  const models = join(process.env.XDG_CACHE_HOME || join(homedir(), '.cache'), 'xpd', 'models');
  mkdirSync(models, { recursive: true });
  const env = {
    PATH: [dirname(xpd), dirname(python), '/usr/local/bin', '/usr/bin', '/bin'].join(':'),
    HOME: home,
    VIRTUAL_ENV: dirname(dirname(python)),
    XPD_BIN: xpd,
    PYTHONPATH: pythonPath,
    NO_COLOR: '1',
    COLUMNS: '100',
    LANG: 'C.UTF-8',
  };
  const sessionEnv = (root) => {
    const cache = `${root}-cache`;
    mkdirSync(join(cache, 'xpd'), { recursive: true });
    symlinkSync(models, join(cache, 'xpd', 'models'));
    return { ...env, XDG_CACHE_HOME: cache };
  };
  const template = join(work, 'template');
  cpSync(join(repository, 'samples'), join(template, 'samples'), { recursive: true });
  const setup = { env: sessionEnv(template), stdio: ['ignore', 'ignore', 'inherit'] };
  execFileSync(python, ['train.py'], { cwd: join(template, 'samples', 'pipeline'), ...setup });
  execFileSync(xpd, ['find', 'rolling mean', '--limit', '1'], { cwd: template, ...setup });

  const problems = [];
  const write = process.env.XPD_EXAMPLES === 'write';
  const written = new Set();
  const ran = { commands: [], tools: [] };
  let sessions = 0;
  const shown = (root, value) => value.replaceAll(root, SHOWN_ROOT);

  function runConsole(root, env, cases, where) {
    const mark = `xpd-example-${process.pid}-${sessions}`;
    const script = cases
      .map(({ command }, index) => `${command.replaceAll(SHOWN_ROOT, root)}\n__status=$?; printf '\\n${mark} ${index}\\n'; (exit $__status)`)
      .join('\n');
    return new Promise((resolve) => {
      const child = spawn('bash', ['-c', `exec 2>&1\n${script}`], {
        cwd: root,
        env,
        stdio: ['ignore', 'pipe', 'ignore'],
      });
      const chunks = [];
      let bytes = 0;
      let overflow = false;
      let timedOut = false;
      const timer = setTimeout(() => {
        timedOut = true;
        child.kill('SIGTERM');
      }, CONSOLE_TIMEOUT_MS);
      child.stdout.on('data', (chunk) => {
        bytes += chunk.length;
        if (bytes > MAX_BUFFER) {
          overflow = true;
          child.kill('SIGTERM');
          return;
        }
        chunks.push(chunk);
      });
      child.once('error', (error) => {
        clearTimeout(timer);
        problems.push(`${where}: console block failed to run: ${error.message}`);
        resolve(null);
      });
      child.once('close', (_code, signal) => {
        clearTimeout(timer);
        if (overflow) {
          problems.push(`${where}: console block exceeded maxBuffer (${MAX_BUFFER})`);
          resolve(null);
          return;
        }
        if (timedOut) {
          problems.push(`${where}: console block timed out after ${CONSOLE_TIMEOUT_MS}ms`);
          resolve(null);
          return;
        }
        if (signal) {
          problems.push(`${where}: console block terminated by signal ${signal}`);
          resolve(null);
          return;
        }
        const stdout = Buffer.concat(chunks).toString('utf8');
        const parts = shown(root, stdout).split(new RegExp(`\\n${mark} \\d+\\n`));
        if (parts.length !== cases.length + 1) {
          problems.push(`${where}: console block ended after ${Math.max(0, parts.length - 1)} of ${cases.length} commands`);
          resolve(null);
          return;
        }
        resolve(cases.map((_, index) => trimmed((parts[index] ?? '').split('\n'))));
      });
    });
  }

  let mcpClient = null;
  let mcpQueue = Promise.resolve();
  function startMcp() {
    if (mcpClient) return mcpClient;
    const child = spawn(python, [join(scripts, 'mcp_examples.py')], {
      cwd: template,
      env: sessionEnv(join(work, 'mcp')),
      stdio: ['pipe', 'pipe', 'pipe'],
    });
    const stderrChunks = [];
    child.stderr.on('data', (chunk) => {
      if (stderrChunks.length < 32) stderrChunks.push(chunk.toString('utf8'));
    });
    const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
    const exited = new Promise((resolve) => child.once('exit', (code, signal) => resolve({ code, signal })));
    process.on('exit', () => child.kill());
    const stderrText = () => {
      const text = stderrChunks.join('').trim();
      return text ? `\n${text}` : '';
    };
    mcpClient = {
      call(request) {
        const runCall = async () => {
          child.stdin.write(`${JSON.stringify(request)}\n`);
          const next = await lines.next();
          if (next.done) {
            const { code, signal } = await exited;
            throw new Error(`mcp_examples.py exited before answering ${request.tool} (code ${code}, signal ${signal})${stderrText()}`);
          }
          return JSON.parse(next.value);
        };
        const result = mcpQueue.then(runCall, runCall);
        mcpQueue = result.then(
          () => undefined,
          () => undefined,
        );
        return result;
      },
      async close() {
        await mcpQueue;
        child.stdin.end();
        const { code, signal } = await exited;
        if (code !== 0 || signal) {
          throw new Error(`mcp_examples.py failed on exit (code ${code}, signal ${signal})${stderrText()}`);
        }
      },
    };
    return mcpClient;
  }

  async function check(file, { tool } = {}) {
    const source = readFileSync(join(repository, file), 'utf8');
    const rewritten = source.split('\n');
    sessions += 1;
    const root = join(work, `session-${sessions}`);
    cpSync(template, root, { recursive: true });
    const env = sessionEnv(root);
    let count = 0;
    const pageCommands = [];
    const pageTools = [];
    let pending = null;
    for (const block of parseMarkdown(source).blocks) {
      const where = `${file}:${block.line}`;
      const title = metaValue(block.meta, 'title');
      if (title && !title.includes(' ')) {
        mkdirSync(dirname(join(root, title)), { recursive: true });
        writeFileSync(join(root, title), `${block.lines.join('\n')}\n`);
      } else if (block.language === 'console') {
        const cases = consoleCases(block);
        const real = await runConsole(root, env, cases, where);
        if (real === null) continue;
        if (write && !written.has(where) && cases.some((example, index) => !linesMatch(trimmed(example.shown), real[index]))) {
          written.add(where);
          rewritten.splice(block.line, block.lines.length, ...cases.flatMap((example, index) => [`$ ${example.command}`, ...real[index]]));
          writeFileSync(join(repository, file), rewritten.join('\n'));
          console.log(`examples.mjs: wrote what xpd prints into ${where}`);
          return check(file, { tool });
        }
        for (const [index, example] of cases.entries()) {
          count += 1;
          pageCommands.push(example.command);
          ran.commands.push(example.command);
          if (!linesMatch(trimmed(example.shown), real[index])) {
            problems.push(`${where}: $ ${example.command}\n  the page shows:\n${trimmed(example.shown).map((line) => `    ${line}`).join('\n')}\n  xpd prints:\n${real[index].map((line) => `    ${line}`).join('\n')}`);
          }
        }
      } else if (tool && block.language === 'json' && block.section === 'Example') {
        const text = block.lines.join('\n');
        if (!pending) {
          pending = { where, text, root: join(root, metaValue(block.meta, 'root') ?? '.') };
          continue;
        }
        count += 1;
        pageTools.push(tool);
        ran.tools.push(tool);
        const call = pending;
        pending = null;
        let parsed;
        try {
          parsed = { args: JSON.parse(call.text.replaceAll(SHOWN_ROOT, root)), result: JSON.parse(text) };
        } catch (error) {
          problems.push(`${call.where}: the arguments or the result of the example are not JSON: ${error.message}`);
          continue;
        }
        const answer = await startMcp().call({ root: call.root, tool, arguments: parsed.args });
        const real = answerValue(shown(root, answer.text), answer.failed);
        if (!valueMatches(parsed.result, real)) {
          problems.push(`${where}: ${tool} ${call.text.trim()}\n  the page shows:\n    ${text.trim()}\n  the tool returns:\n    ${JSON.stringify(real)}`);
        }
      }
    }
    if (pending) problems.push(`${pending.where}: the example shows the arguments of a call and no result`);
    return { count, commands: pageCommands, tools: pageTools };
  }

  async function finish() {
    if (mcpClient) await mcpClient.close();
    if (problems.length) {
      throw new Error(`${problems.length} problems with the examples of the pages:\n\n${problems.join('\n\n')}`);
    }
    return ran;
  }

  return { check, finish, report: (problem) => problems.push(problem) };
}
