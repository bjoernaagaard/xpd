// Gap: drives CLI, MCP, and example reference page generation from the compiled xpd binary; Fumadocs has no built-in Rust CLI/MCP doc generator.
// Upstream: https://github.com/fuma-nama/fumadocs
import assert from 'node:assert/strict';
import { packageVersion } from './check-version.mjs';

import { existsSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { availableParallelism } from 'node:os';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { parseMarkdown } from '../src/markdown.mjs';
import { exampleRunner } from './examples.mjs';
import { generateMcpReference } from './mcp-reference.mjs';
import { generateCommandReference } from './command-reference.mjs';
import { buildXpd, run } from './exec.mjs';

const website = join(dirname(fileURLToPath(import.meta.url)), '..');
const repository = join(website, '..');
const authored = join(website, 'reference');
const docs = join(website, 'src', 'content', 'docs');
const venv = join(website, '.mcp-venv');
const PYTHON_VERSION = '3.14';

const runInRepository = (command, args, options = {}) => run(command, args, { cwd: repository, ...options });

const SAMPLE_LIBRARIES = ['pandas==3.1.2', 'pyarrow==26.0.1', 'scikit-learn==1.9.1', 'joblib==1.6.0', 'numpy==2.5.5', 'plotly==7.2.0'].map((pin) =>
  process.env.XPD_NEWEST_LIBRARIES ? pin.split('==')[0] : pin,
);

function serverPython() {
  const python = join(venv, process.platform === 'win32' ? 'Scripts/python.exe' : 'bin/python');
  const stamp = join(venv, '.xpd-deps.json');
  const expected = JSON.stringify({ python: PYTHON_VERSION, packages: SAMPLE_LIBRARIES });
  if (!process.env.XPD_NEWEST_LIBRARIES && existsSync(python) && existsSync(stamp) && readFileSync(stamp, 'utf8') === expected) {
    return python;
  }
  runInRepository('uv', ['venv', '--quiet', '--allow-existing', '--python', PYTHON_VERSION, venv]);
  runInRepository('uv', ['pip', 'install', '--quiet', '--upgrade', '--python', venv, ...SAMPLE_LIBRARIES]);
  writeFileSync(stamp, expected);
  return python;
}

function mcpListing(xpd, python) {
  return JSON.parse(
    runInRepository(python, [join(website, 'scripts', 'mcp_listing.py')], {
      env: { ...process.env, XPD_BIN: xpd },
      stdio: ['ignore', 'pipe', 'ignore'],
    }),
  );
}

const NO_EXAMPLE = {
  'xpd lsp': 'It speaks the Language Server Protocol on stdin, which no shell line shows.',
  discovery_gate: 'Its arguments hold a discovery record, which is 28 kB for samples/pipeline.',
};

export async function generateReference(xpd) {
  for (const stale of ['chart-examples', 'table-examples', 'view-examples']) {
    rmSync(join(docs, 'guides', stale), { recursive: true, force: true });
  }
  const python = serverPython();
  const examples = exampleRunner({ repository, xpd, python, pythonPath: join(repository, 'python') });
  const commands = JSON.parse(runInRepository(xpd, ['commands']));
  const commandFolder = join(authored, 'commands');

  const flagsOf = new Map(
    commands.map((command) => [
      command.name,
      new Set(command.arguments.flatMap((arg) => [arg.long, ...(arg.aliases ?? [])].filter(Boolean).map((name) => `--${name}`))),
    ]),
  );
  const canonical = new Map(commands.flatMap((command) => [command.name, ...command.aliases.map((alias) => command.name.replace(/\S+$/, alias))].map((name) => [name, command.name])));
  async function runExamples(source, name, options) {
    const file = relative(repository, source);
    const page = await examples.check(file, NO_EXAMPLE[name] ? {} : options);
    const spellings = [...canonical].filter(([, command]) => command === name).map(([spelling]) => new RegExp(`\\b${spelling}\\b`));
    const ranIt = options?.tool
      ? page.tools.includes(options.tool)
      : page.commands.some((command) => spellings.some((spelling) => spelling.test(command.replaceAll('uvx xpd@latest', 'xpd'))));
    if (ranIt === Boolean(NO_EXAMPLE[name])) {
      examples.report(ranIt ? `${file} runs an example of ${name}, so take ${name} out of NO_EXAMPLE` : `${file} needs an example that runs ${name}`);
    }
  }

  const builtinFlags = new Set(['--help', '--version']);

  function unknownFlags(source, pageCommand) {
    const problems = [];
    const check = (snippet, context) => {
      const words = snippet.replace(/^\$\s+/, '').replace(/^uvx\s+/, '').replace(/^xpd@latest\b/, 'xpd').split(/\s+/);
      if (words[0] !== 'xpd') return;
      let name = 'xpd';
      for (const word of words.slice(1)) {
        const longer = `${name} ${word}`;
        if (!canonical.has(longer)) break;
        name = longer;
      }
      const command = canonical.get(name);
      if (!command) return;
      for (const word of words) {
        const flag = word.match(/^(--[a-z][a-z0-9-]*)/)?.[1];
        if (flag && !builtinFlags.has(flag) && !flagsOf.get(command).has(flag) && command !== 'xpd mcp') {
          problems.push(`${flag} in ${context}`);
        }
      }
    };
    for (const { line, fenced, isFence } of parseMarkdown(source).lines) {
      if (isFence) continue;
      if (fenced) {
        check(line.trim(), `"${line.trim()}"`);
        continue;
      }
      for (const [, span] of line.matchAll(/`([^`]+)`/g)) {
        if (span.startsWith('xpd ') || span.startsWith('uvx xpd ') || span.startsWith('uvx xpd@latest ')) check(span, `\`${span}\``);
        else if (pageCommand && /^--[a-z][a-z0-9-]*$/.test(span.split(/[ =]/)[0])) {
          const flag = span.split(/[ =]/)[0];
          if (!builtinFlags.has(flag) && !flagsOf.get(pageCommand).has(flag)) problems.push(`${flag} in \`${span}\``);
        }
      }
    }
    return problems;
  }

  const flagProblems = [];
  const exampleTasks = [];
  const mcp = mcpListing(xpd, python);
  const version = runInRepository(xpd, ['--version']).trim().replace(/^xpd /, '');
  console.log(xpd, version);
  const expected = packageVersion();
  assert.equal(version.split(' ')[0], expected, 'CLI version');
  assert.equal(mcp.server.version, version, 'MCP server version');
  const checkFlags = (source, markdown, name) => {
    const file = relative(repository, source);
    flagProblems.push(...unknownFlags(markdown, name).map((problem) => `${file}: ${problem}`));
  };
  await generateCommandReference(commands, {
    repository,
    commandFolder,
    commandsOut: join(docs, 'commands'),
    serverHelp: mcp.help,
    version,
    checkExample: async (source, markdown, name) => {
      checkFlags(source, markdown, name);
      exampleTasks.push(() => runExamples(source, name));
    },
  });

  const mcpFolder = join(authored, 'mcp');
  await generateMcpReference(mcp, {
    repository,
    mcpFolder,
    mcpOut: join(docs, 'mcp'),
    checkExample: async (source, markdown, name) => {
      checkFlags(source, markdown, null);
      exampleTasks.push(() => runExamples(source, name, { tool: name }));
    },
  });

  function docFiles(folder) {
    if (!existsSync(folder)) return [];
    return readdirSync(folder, { recursive: true })
      .filter((file) => /\.mdx?$/.test(file))
      .map((file) => join(folder, file));
  }

  const guides = join(docs, 'guides');
  const otherPages = [join(repository, 'README.md'), join(docs, 'index.md'), join(commandFolder, 'README.md'), ...['index', 'resources', 'prompts'].map((name) => join(mcpFolder, `${name}.md`)), ...docFiles(guides)];
  for (const source of otherPages) {
    const file = relative(repository, source);
    flagProblems.push(...unknownFlags(readFileSync(source, 'utf8'), null).map((problem) => `${file}: ${problem}`));
    exampleTasks.push(() => examples.check(file));
  }

  const concurrency = process.env.XPD_EXAMPLES === 'write' ? 1 : Math.max(1, Math.min(availableParallelism(), 4, exampleTasks.length));
  let taskCursor = 0;
  await Promise.all(
    Array.from({ length: concurrency }, async () => {
      while (taskCursor < exampleTasks.length) {
        const index = taskCursor;
        taskCursor += 1;
        await exampleTasks[index]();
      }
    }),
  );

  if (flagProblems.length) {
    throw new Error(`Pages name flags that their command does not take:\n${flagProblems.join('\n')}`);
  }

  const ran = await examples.finish();

  console.log(
    `reference.mjs: ran ${ran.commands.length} commands and ${ran.tools.length} tool calls of the examples, and wrote ${commands.length} command pages and ${mcp.tools.length} tool pages, with ` +
      `${mcp.resources.length} resources, ${mcp.resource_templates.length} templates and ${mcp.prompts.length} prompts`,
  );
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await generateReference(buildXpd(repository));
}
