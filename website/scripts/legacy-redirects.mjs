// Gap: emits static HTML redirect pages with client-side fragment routing because Next.js output: "export" does not support redirects().
// Upstream: https://github.com/vercel/next.js/issues/55393
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { siteUrl } from '../src/markdown.mjs';

const website = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const outDir = join(website, 'out');
const rulesIndexPath = join(website, 'public', 'data', 'rules-index.json');
const headingSlug = (title) => title.toLowerCase().replace(/\s+/g, '-');

function buildFragments() {
  const rulesData = existsSync(rulesIndexPath)
    ? JSON.parse(readFileSync(rulesIndexPath, 'utf8'))
    : { rules: [], packs: [] };

  const rulesFrags = {
    'write-a-rule': 'guides/write-a-rule/',
    'when-a-rule-has-a-fix': 'guides/write-a-rule/#contribute-a-rule-to-xpd',
    'index-a-new-pack': 'guides/write-a-rule/#index-a-new-library-pack',
  };
  for (const r of rulesData.rules ?? []) {
    const [, ruleSlug] = r.id.split('/');
    if (ruleSlug) rulesFrags[ruleSlug] = `rules/${r.pack}/${ruleSlug}/`;
  }
  for (const p of rulesData.packs ?? []) {
    rulesFrags[headingSlug(p.title)] ??= `rules/${p.pack}/`;
  }

  const commandsDir = join(outDir, 'commands');
  const commandFrags = {
    fixes: 'commands/check/#fix-modes',
    'output-and-exit-codes': 'commands/check/#exit-status',
    'select-rules': 'commands/check/#options',
    'project-rules': 'commands/check/#project-rules',
    'suppress-an-issue': 'commands/check/#suppress-an-issue',
    ranking: 'commands/find/#hybrid-ranking-and-offline-cache',
    'index-file': 'commands/find/',
    'public-names': 'commands/find/',
    recipes: 'commands/find/',
    'discovery-questions': 'commands/find/#playbooks',
  };
  if (existsSync(commandsDir)) {
    for (const entry of readdirSync(commandsDir, { withFileTypes: true })) {
      if (entry.isDirectory()) {
        commandFrags[entry.name] = `commands/${entry.name}/`;
      }
    }
  }

  const claudeCodeFrags = {
    'agent-skill': 'guides/claude-code/#shell-only-agents',
    'mcp-server': 'guides/mcp/',
  };

  const mcpFrags = {
    install: 'guides/mcp/#connect-a-client',
    'how-a-call-runs': 'mcp/#how-a-call-runs',
    tools: 'mcp/#tools',
    'confirmation-of-unsafe-fixes': 'commands/check/',
    'background-tasks': 'mcp/#errors',
    resources: 'mcp/resources/',
    prompts: 'mcp/prompts/',
    settings: 'guides/mcp/#project-root-and-security',
    http: 'guides/mcp/#serve-over-http-or-test-from-a-shell',
    'other-ways-to-run-it': 'guides/mcp/#serve-over-http-or-test-from-a-shell',
    'library-discovery': 'commands/find/',
    'the-discovery-record': 'mcp/tools/discovery_gate/',
    'the-discovery-gate': 'mcp/tools/discovery_gate/',
  };

  const lspFrags = {
    'what-the-editor-gets': 'guides/editors/#code-actions-hover-and-cell-files',
    diagnostics: 'guides/editors/#code-actions-hover-and-cell-files',
    'code-actions': 'guides/editors/#code-actions-hover-and-cell-files',
    hover: 'guides/editors/#code-actions-hover-and-cell-files',
    'chained-assignment': 'guides/editors/#code-actions-hover-and-cell-files',
    'the-project-and-its-venv': 'guides/editors/#workspace-resolution-and-scope',
    'project-rules': 'guides/editors/#workspace-resolution-and-scope',
    settings: 'guides/editors/#workspace-resolution-and-scope',
    'what-the-server-leaves-out': 'guides/editors/#workspace-resolution-and-scope',
    'set-up-an-editor': 'guides/editors/#set-up-an-editor',
    neovim: 'guides/editors/#neovim',
    helix: 'guides/editors/#helix',
    zed: 'guides/editors/#zed',
    'vs-code-and-editors-built-on-it': 'guides/editors/#vs-code-and-editors-built-on-it',
    'another-editor': 'guides/editors/#another-editor',
  };

  return [
    { path: 'commands.html', page: 'commands/', fragments: commandFrags },
    { path: 'claude-code.html', page: 'guides/claude-code/', fragments: claudeCodeFrags },
    { path: 'claude-code/index.html', page: 'guides/claude-code/', fragments: claudeCodeFrags },
    { path: 'mcp.html', page: 'guides/mcp/', fragments: mcpFrags },
    { path: 'code-mode.html', page: 'guides/audit/', fragments: {} },
    { path: 'code-mode/index.html', page: 'guides/audit/', fragments: {} },
    { path: 'lsp.html', page: 'guides/editors/', fragments: lspFrags },
    { path: 'lsp/index.html', page: 'guides/editors/', fragments: lspFrags },
    { path: 'rules.html', page: 'rules/', fragments: rulesFrags },
  ];
}

function legacyHtml(origin, base, { page, fragments }) {
  const root = base.endsWith('/') ? base : `${base}/`;
  const target = `${root}${page}`;
  const canonical = new URL(target, origin).href;
  const script = `const to=${JSON.stringify(fragments)};const id=decodeURIComponent(location.hash.slice(1));location.replace(${JSON.stringify(root)}+(Object.hasOwn(to,id)?to[id]:${JSON.stringify(page)}));`;
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>xpd: this page has moved</title>
<meta name="robots" content="noindex">
<link rel="canonical" href="${canonical}">
<script>${script}</script>
<noscript><meta http-equiv="refresh" content="0; url=${target}"></noscript>
</head>
<body>
<p>This page has moved to <a href="${target}">${target}</a>.</p>
</body>
</html>
`;
}

const idCache = new Map();
function idsOf(targetPage) {
  const htmlPath = join(outDir, targetPage, 'index.html');
  if (!existsSync(htmlPath)) return null;
  if (!idCache.has(htmlPath)) {
    const html = readFileSync(htmlPath, 'utf8');
    idCache.set(htmlPath, new Set([...html.matchAll(/\bid="([^"]+)"/g)].map((m) => m[1])));
  }
  return idCache.get(htmlPath);
}

const pages = buildFragments();
const problems = [];
for (const entry of pages) {
  if (!idsOf(entry.page)) {
    problems.push(`${entry.path} -> ${entry.page}: missing target page`);
  }
  for (const [frag, target] of Object.entries(entry.fragments)) {
    const hash = target.indexOf('#');
    const targetPage = hash === -1 ? target : target.slice(0, hash);
    const anchor = hash === -1 ? '' : target.slice(hash + 1);
    const ids = idsOf(targetPage);
    if (!ids) {
      problems.push(`${entry.path}#${frag} -> ${target}: missing target page`);
    } else if (anchor && !ids.has(anchor)) {
      problems.push(`${entry.path}#${frag} -> ${target}: missing heading #${anchor}`);
    }
  }
}
if (problems.length) {
  throw new Error(`legacy-redirects.mjs validation failed:\n${problems.join('\n')}`);
}

for (const entry of pages) {
  const dest = join(outDir, entry.path);
  mkdirSync(dirname(dest), { recursive: true });
  writeFileSync(dest, legacyHtml(siteUrl.origin, siteUrl.pathname, entry));
}
console.log(`legacy-redirects.mjs: wrote and verified ${pages.length} legacy redirect stubs`);
