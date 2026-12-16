// Gap: generates Fumadocs rule and pack catalog pages from xpd rules --builtin JSON; Fumadocs has no built-in rule catalog generator.
// Upstream: https://github.com/fuma-nama/fumadocs
import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { editUrl, firstSentence, page, parseMarkdown, splitTitle, yaml } from '../src/markdown.mjs';
import { orderedPacks, packPage } from '../src/packs.mjs';
import { buildXpd, run } from './exec.mjs';

const website = join(dirname(fileURLToPath(import.meta.url)), '..');
const repository = join(website, '..');
const rulesFolder = join(repository, 'rules');
const out = join(website, 'src', 'content', 'docs', 'rules');

const summary = (doc) => firstSentence(doc).replaceAll('`', '');

function fixText(rule) {
  switch (rule.remediation) {
    case 'safe':
      return 'safe, with `uvx xpd@latest check --fix`';
    case 'unsafe':
      return 'unsafe, with `uvx xpd@latest check --fix --unsafe-fixes`';
    case 'plan':
      return 'fix plan, with `uvx xpd@latest check --plan` and `uvx xpd@latest check --apply-plan`';
    default:
      return 'none, edit by hand';
  }
}

function severityText(rule) {
  if (rule.style !== 'house') return rule.severity;
  const strict = rule.severities.strict === rule.severities.default ? '' : `, and ${rule.severities.strict} with \`style = "strict"\``;
  return `${rule.severities.default}${strict}. A rule of the [house style](../../../commands/check/#house-style)`;
}

function reviewQuestions(rule, exampleGalleries) {
  if (!rule.questions?.length) return [];
  return [
    '## Questions of the presentation review',
    '',
    'The rule reports in code what these questions of the [presentation guides](../../../guides/present/) (`xpd charts`, `xpd tables`, and `xpd views`) ask of the drawn display.',
    '',
    '| Question | Page | Principle | What it asks |',
    '| --- | --- | --- | --- |',
    ...rule.questions.map((question) => {
      const { id } = question;
      const slug = exampleGalleries instanceof Map
        ? exampleGalleries.get(id)
        : (exampleGalleries.has(id) ? 'chart-examples' : undefined);
      const link = slug ? `[${id}](../../../guides/${slug}/${id}/)` : id;
      return `| ${link} | ${question.page} | ${question.principle} | ${question.text.replaceAll('|', '\\|')} |`;
    }),
    '',
  ];
}

export function generateRules(xpd, exampleIds = new Set()) {
  const catalog = JSON.parse(
    run(xpd, ['catalog', '--builtin', '--format', 'json'], { cwd: repository }),
  );

  const grouped = new Map();
  for (const rule of catalog) {
    if (!rule.doc) {
      throw new Error(`xpd rules gives ${rule.package}/${rule.rule} no doc`);
    }
    const list = grouped.get(rule.package) ?? [];
    list.push(rule);
    grouped.set(rule.package, list);
  }

  const packs = orderedPacks(grouped.keys());
  const ruleIdsByPack = new Map(packs.map((pack) => [pack, new Set(grouped.get(pack).map((r) => r.rule))]));

  function siteLinks(markdown, currentPack, depth) {
    const up = '../'.repeat(depth);
    const fromPack = depth === 1 ? './' : '../';
    return markdown.replace(
      /\]\(((?:\.\.\/([^/)]+)\/)?([^/)]+)\.md)(#[^)]*)?\)/g,
      (all, _path, linkedPack, name, fragment = '') => {
        const owner = linkedPack ?? currentPack;
        if (!ruleIdsByPack.has(owner)) return all;
        if (name !== 'pack' && !ruleIdsByPack.get(owner).has(name)) return all;
        const target = linkedPack ? `${up}${linkedPack}/` : fromPack;
        return `](${name === 'pack' ? target : `${target}${name}/`}${fragment})`;
      },
    );
  }

  rmSync(out, { recursive: true, force: true });
  const pages = new Map(packs.map((pack) => [pack, packPage(pack)]));

  for (const pack of packs) {
    const rules = grouped.get(pack);
    const folder = join(out, pack);
    mkdirSync(folder, { recursive: true });
    const { title, body: packBody } = pages.get(pack);
    for (const rule of rules) {
      const versions = rule.since ? `${title} ${rule.since}+` : 'All versions';
      const body = [
        `| Pack | Severity | Fix | Versions |`,
        `| --- | --- | --- | --- |`,
        `| [${title}](../) | ${severityText(rule)} | ${fixText(rule)} | ${versions} |`,
        '',
        siteLinks(rule.doc.replaceAll(/`xpd (?=check\b|find\b|plan\b|equiv\b)/g, '`uvx xpd@latest '), pack, 2),
        '',
        ...reviewQuestions(rule, exampleIds),
        '## Diagnostic message',
        '',
        '```text',
        rule.message,
        '```',
        '',
        `See all rules in the [${title} pack](../).`,
      ].join('\n');
      writeFileSync(
        join(folder, `${rule.rule}.md`),
        page(
          {
            title: yaml(`${pack}/${rule.rule}`),
            description: yaml(summary(rule.doc)),
            editUrl: yaml(editUrl(`rules/${pack}/${rule.rule}.md`)),
          },
          body,
        ),
      );
    }

    for (const rule of rules) {
      const rendered = readFileSync(join(folder, `${rule.rule}.md`), 'utf8');
      if (rule.remediation === 'plan' && !rendered.includes('| fix plan, with `uvx xpd@latest check --plan`')) {
        throw new Error(`Missing plan in ${pack}/${rule.rule}`);
      }
    }

    const ids = new Map(rules.map((rule) => [rule.rule, rule]));
    const listed = new Set();
    const lines = [];
    let table = [];
    const flush = () => {
      if (table.length) {
        lines.push('| Rule | Severity | Fix | What it finds |', '| --- | --- | --- | --- |', ...table);
        table = [];
      }
    };
    for (const { line, fenced } of parseMarkdown(packBody).lines) {
      const id = !fenced && line.match(/^- (\S+)$/)?.[1];
      if (id && ids.has(id)) {
        const rule = ids.get(id);
        listed.add(id);
        table.push(`| [${id}](./${id}/) | ${rule.severity} | ${rule.remediation} | ${summary(rule.doc).replaceAll('|', '\\|')} |`);
        continue;
      }
      flush();
      lines.push(line);
    }
    flush();
    const unlistedRules = rules.filter((rule) => !listed.has(rule.rule)).map((rule) => rule.rule);
    if (unlistedRules.length) {
      throw new Error(`rules/${pack}/pack.md does not list ${unlistedRules.join(', ')}`);
    }
    const count = (remediation) => rules.filter((rule) => rule.remediation === remediation).length;
    const statsTable = [
      '| Rules | Safe fix | Unsafe fix | Fix plan | No fix |',
      '| ---: | ---: | ---: | ---: | ---: |',
      `| ${rules.length} | ${count('safe')} | ${count('unsafe')} | ${count('plan')} | ${count('none')} |`,
    ].join('\n');
    const rendered = siteLinks(lines.join('\n'), pack, 1).trim();
    const splitAt = rendered.indexOf('\n\n');
    const pageBody = splitAt === -1
      ? `${rendered}\n\n${statsTable}`
      : `${rendered.slice(0, splitAt)}\n\n${statsTable}\n\n${rendered.slice(splitAt + 2)}`;
    writeFileSync(
      join(folder, 'index.md'),
      page(
        {
          title: yaml(title),
          description: yaml(`The ${rules.length} xpd ${rules.length === 1 ? 'rule' : 'rules'} for ${title}.`),
          editUrl: yaml(editUrl(`rules/${pack}/pack.md`)),
        },
        pageBody,
      ),
    );
  }

  const overview = splitTitle(readFileSync(join(rulesFolder, 'README.md'), 'utf8'), 'rules/README.md').body;
  const table = [
    '| Pack | Rules | Safe fix | Unsafe fix | Fix plan | No fix |',
    '| --- | ---: | ---: | ---: | ---: | ---: |',
    ...packs.map((pack) => {
      const rules = grouped.get(pack);
      const count = (remediation) => rules.filter((rule) => rule.remediation === remediation).length;
      return `| [${pages.get(pack).title}](./${pack}/) | ${rules.length} | ${count('safe')} | ${count('unsafe')} | ${count('plan')} | ${count('none')} |`;
    }),
    `| All packs | ${catalog.length} | ${['safe', 'unsafe', 'plan', 'none'].map((r) => catalog.filter((rule) => rule.remediation === r).length).join(' | ')} |`,
  ];
  writeFileSync(
    join(out, 'index.md'),
    page(
      {
        title: yaml('Rules'),
        description: yaml(`The ${catalog.length} rules that xpd checks, by pack.`),
        editUrl: yaml(editUrl('rules/README.md')),
      },
      `${overview.trim()}\n\n${table.join('\n')}`,
    ),
  );

  const DOMAIN_GROUPS = [
    { name: 'Dataframes & Arrays', packs: ['pandas', 'polars', 'numpy', 'scipy'] },
    { name: 'Features & Preprocessing', packs: ['feature-engineering', 'feature_engine', 'skrub', 'category_encoders', 'optbinning'] },
    { name: 'ML, Ensembles & Tuning', packs: ['sklearn', 'sklego', 'lightgbm', 'xgboost', 'glum', 'quantile_forest', 'optuna', 'optuna_integration', 'skore'] },
    { name: 'Uncertainty & Explainability', packs: ['mapie', 'venn_abers', 'pymc', 'model_diagnostics', 'interpret', 'shap', 'fippy', 'effector'] },
    { name: 'Time Series & Econometrics', packs: ['time-series', 'statsmodels', 'linearmodels', 'arch', 'tslearn', 'coreforecast', 'statsforecast', 'mlforecast', 'hierarchicalforecast', 'utilsforecast'] },
    { name: 'Optimization, Pipelines & AI', packs: ['cvxpy', 'pymoo', 'skfolio', 'plotly', 'hamilton', 'dspy'] },
    { name: 'Python & Code Quality', packs: ['python', 'optimize', 'harden', 'untangle', 'xpd'] },
  ];
  const groupByPack = new Map();
  for (const g of DOMAIN_GROUPS) {
    for (const p of g.packs) groupByPack.set(p, g.name);
  }
  const dataDir = join(website, 'public', 'data');
  mkdirSync(dataDir, { recursive: true });
  const rulesIndex = {
    groups: DOMAIN_GROUPS.map((g) => ({
      name: g.name,
      packs: g.packs.filter((p) => grouped.has(p)),
    })),
    packs: packs.map((pack) => ({
      pack,
      title: pages.get(pack).title,
      group: groupByPack.get(pack) ?? 'Other Packs',
      count: grouped.get(pack).length,
    })),
    rules: catalog.map((r) => ({
      id: `${r.package}/${r.rule}`,
      pack: r.package,
      packTitle: pages.get(r.package).title,
      group: groupByPack.get(r.package) ?? 'Other Packs',
      severity: r.severity,
      fix: r.remediation,
      summary: summary(r.doc),
      href: `/rules/${r.package}/${r.rule}/`,
    })),
  };
  writeFileSync(join(dataDir, 'rules-index.json'), `${JSON.stringify(rulesIndex)}\n`);

  console.log(`rules.mjs: wrote ${catalog.length} rule pages and ${packs.length} pack pages`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  generateRules(buildXpd(repository));
}
