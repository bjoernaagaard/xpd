import { execFile, spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { availableParallelism } from 'node:os';
import { basename, dirname, relative, join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { parseArgs, promisify } from 'node:util';
import { editUrl, page, yaml } from '../src/markdown.mjs';
import { MAX_BUFFER, run } from './exec.mjs';
import { proseIssues } from './prose-lint.mjs';
import { validateReview } from './presentation-gallery-review.mjs';

const execFileAsync = promisify(execFile);
const script = fileURLToPath(import.meta.url);
const website = resolve(dirname(script), '..');
const repository = dirname(website);
const sources = join(website, 'examples', 'charts');
const sharedSources = join(website, 'examples', 'gallery');
const astro = join(website, '.astro');
const pythonHelper = join(website, 'scripts', 'chart-example.py');
const extractor = join(repository, 'py', 'figure_facts.py');
const variants = ['before', 'after'];
const WORKFLOW_GALLERIES = [
  {
    workflow: 'charts',
    slug: 'chart-examples',
    title: 'Chart gallery',
    sidebarLabel: 'All before and after charts',
    description: (count) => `Compare before and after Plotly displays for all ${count} single-panel chart principles.`,
  },
  {
    workflow: 'tables',
    slug: 'table-examples',
    title: 'Table gallery',
    sidebarLabel: 'All before and after tables',
    description: (count) => `Compare before and after Plotly and great-tables displays for all ${count} presentation table principles.`,
  },
  {
    workflow: 'views',
    slug: 'view-examples',
    title: 'View gallery',
    sidebarLabel: 'All before and after views',
    description: (count) => `Compare before and after Plotly displays for all ${count} multi-panel, map, network, and report view principles.`,
  },
];
const galleryOf = (workflow) => {
  const { slug, title } = WORKFLOW_GALLERIES.find((gallery) => gallery.workflow === workflow);
  return { slug, title, workflow };
};
const bookOrder = {
  tufte: 0,
  cleveland: 1,
  wilke: 2,
  knaflic: 3,
  tufte1997: 4,
  few: 5,
  jenkinson: 6,
  munzner: 7,
  miller: 8,
  aigner: 9,
};
const shellQuote = (value) => "'" + value.replaceAll("'", "'\\''") + "'";
const step = (command, args) => run(command, args, { cwd: repository, timeout: 60_000 });
const text = (value) => typeof value === 'string' && value.trim().length > 0;

async function stepAsync(command, args) {
  const { stdout } = await execFileAsync(command, args, {
    cwd: repository,
    encoding: 'utf8',
    maxBuffer: MAX_BUFFER,
    timeout: 60_000,
  });
  return stdout;
}

function readCatalog(xpd, python, ids) {
  let books = {};
  const questions = [];
  for (const { workflow } of WORKFLOW_GALLERIES) {
    const payload = JSON.parse(step(xpd, [workflow, '--questions', '--format', 'json']));
    books = { ...books, ...payload.books };
    const emitted = new Set(payload.findings.map(({ id }) => id));
    for (const question of payload.questions) {
      if (question.primary_workflow === workflow) {
        question.workflow_finding_kinds = question.finding_kinds.filter((kind) => emitted.has(kind));
        questions.push(question);
      }
    }
  }
  const byId = new Map(questions.map((question) => [question.id, question]));
  const owners = new Map();
  const problems = [];
  function register(source, members, shared) {
    const workflows = new Set();
    for (const id of members) {
      const question = byId.get(id);
      if (!question) problems.push(`unknown principle ${id} in ${source}`);
      else workflows.add(question.primary_workflow);
      if (owners.has(id)) problems.push(`double coverage: ${id} in ${owners.get(id).source} and ${source}`);
      owners.set(id, { source, members, shared });
    }
    if (workflows.size > 1) problems.push(`wrong gallery: ${members.map((id) => `${id} (${byId.get(id)?.gallery})`).join(', ')} in ${source}`);
  }
  for (const file of readdirSync(sources)) register(join(sources, file), [file.replace(/\.py$/, '')], false);
  const shared = JSON.parse(step(python, [pythonHelper, 'catalog', sharedSources]));
  for (const [file, members] of Object.entries(shared)) register(join(sharedSources, file), members, true);
  for (const id of byId.keys()) if (!owners.has(id)) problems.push(`missing principle: ${id}`);
  for (const id of ids ?? []) if (!byId.has(id)) problems.push(`unknown principle: ${id}`);
  if (problems.length) throw new Error(`Presentation example coverage failed\n${problems.join('\n')}`);
  return { books, questions, owners };

}

function startPythonWorker(python) {
  const child = spawn(python, [pythonHelper, 'worker', extractor], {
    cwd: repository,
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  const stderrChunks = [];
  child.stderr.on('data', (chunk) => {
    if (stderrChunks.length < 32) stderrChunks.push(chunk.toString('utf8'));
  });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const exited = new Promise((resolveExit) => child.once('exit', (code, signal) => resolveExit({ code, signal })));
  return {
    async call(payload) {
      child.stdin.write(`${JSON.stringify(payload)}\n`);
      const next = await lines.next();
      if (next.done) {
        const { code, signal } = await exited;
        const err = stderrChunks.join('').trim();
        throw new Error(`chart-example.py worker exited (code ${code}, signal ${signal})${err ? `\n${err}` : ''}`);
      }
      const parsed = JSON.parse(next.value);
      if (!parsed.ok) throw new Error(parsed.error || 'chart-example.py worker failed');
      return parsed;
    },
    async close() {
      child.stdin.end();
      await exited;
    },
  };
}

function checkMetadata(example, source) {
  const strings = [example?.source, example?.question, example?.book?.quote,
    ...variants.flatMap((variant) => [example?.[variant]?.caption, example?.[variant]?.summary])];
  if (!strings.every(text) || !Number.isSafeInteger(example.book?.page) || example.book.page <= 0) {
    throw new Error('EXAMPLE needs source, question, book quote and page, and both captions and summaries');
  }
  const issues = proseIssues(`Source. ${strings.join('\n\n')}`, source);
  if (issues.length) throw new Error(issues.join('\n'));
}

async function measureFigure(xpd, workflow, variant, file, payload) {
  const report = JSON.parse(await stepAsync(xpd, [workflow, file, '--adapter', `cat ${shellQuote(payload)}`, '--format', 'json', '--limit', '0']));
  const runtime = report.read?.facts;
  const measured = runtime?.figures?.[0];
  if (report.read?.files !== 1 || report.read?.python !== 1 || runtime?.error || runtime?.figures?.length !== 1
    || measured.name !== variant || !['plotly', 'great-tables'].includes(measured.library) || (measured.unresolved ?? null) !== null
    || !measured.facts || !Array.isArray(report.findings)) {
    throw new Error(`expected one scanned Python file and one measured Plotly or great-tables figure: ${JSON.stringify(report)}`);
  }
  return report;
}

function questionComparator(catalog) {
  const position = new Map(catalog.map(({ id }, index) => [id, index]));
  return (a, b) => {
    const bookDiff = (bookOrder[a.book] ?? 9) - (bookOrder[b.book] ?? 9);
    if (bookDiff !== 0) return bookDiff;
    if (a.page !== b.page) return a.page - b.page;
    return position.get(a.id) - position.get(b.id);
  };
}

function resolveQuotedBook(question, example, booksMeta) {
  const sources = question.sources ?? [];
  const norm = (value) => String(value ?? '').trim().replace(/\s+/g, ' ').toLowerCase();
  const quote = norm(example.book.quote);
  const page = example.book.page;
  const matchedBooks = [...new Set(
    sources
      .filter((src) => src.page === page && src.quote && (norm(src.quote).includes(quote) || quote.includes(norm(src.quote))))
      .map((src) => src.book),
  )];
  if (matchedBooks.length > 1) {
    throw new Error(`ambiguous book quote match for ${question.id}: ${matchedBooks.join(', ')}`);
  }
  if (matchedBooks.length === 1) return matchedBooks[0];
  if (example.book.book) {
    if (!booksMeta?.[example.book.book]) {
      throw new Error(`unknown example.book.book ${example.book.book}`);
    }
    return example.book.book;
  }
  if (['tufte', 'cleveland', 'wilke'].includes(question.book)) return question.book;
  throw new Error(`example quote on p. ${page} for ${question.id} does not match any source in charts.yml`);
}

async function generateExample(worker, group, booksMeta, paths, xpd, version, orders) {
  const { source, members, shared } = group;
  const id = basename(source, '.py');
  const workflow = members[0].primary_workflow;
  const color = members.some((question) => question.id === 'color-deficient');
  try {
    const work = join(paths.work, id);
    const assets = join(paths.assets, id);
    mkdirSync(work);
    mkdirSync(assets);
    const { cached, example: metadata, table } = await worker.call({ id, source, work, assets, color });
    const reports = {};
    for (const variant of variants) {
      try {
        reports[variant] = await measureFigure(xpd, workflow, variant, join(work, `${variant}.py`), join(work, `${variant}.adapter.json`));
      } catch (error) {
        throw new Error(`${variant}: ${error.message}`, { cause: error });
      }
    }
    const extraLogs = [];
    for (const variant of variants) {
      copyFileSync(join(work, `${variant}.py`), join(assets, `${variant}.py`));
      if (color && variant === 'before') {
        const publicReport = await measureFigure(xpd, workflow, variant, join(work, 'before.py'), join(work, 'public-before.adapter.json'));
        if (publicReport.findings.some(({ kind }) => kind === 'cvd-collision')) {
          throw new Error(`public before color gate: ${JSON.stringify(publicReport.findings)}`);
        }
        extraLogs.push('color-deficient public before | color gate passed');
      } else {
        copyFileSync(join(work, `${variant}.json`), join(assets, `${variant}.json`));
      }
    }
    validateReview(members, reports, shared);
    for (const line of extraLogs) console.log(line);
    const items = members.map((question) => {
      const member = metadata.principles?.[question.id];
      const example = shared ? {
        source: metadata.source, question: member.question, book: member.book,
        before: { caption: member.before?.caption, summary: metadata.before?.summary },
        after: { caption: member.after?.caption, summary: metadata.after?.summary },
      } : metadata;
      checkMetadata(example, source);
      const related = members.filter((other) => other.id !== question.id)
        .map(({ id, principle }) => ({ id, principle }));
      const citationList = (question.sources ?? []).map((src) => ({
        book: src.book,
        short: booksMeta?.[src.book]?.short ?? src.book,
        title: booksMeta?.[src.book]?.title ?? src.book,
        page: src.page,
        chapter: src.chapter,
      }));
      const quotedBook = resolveQuotedBook(question, example, booksMeta);
      const props = {
        id: question.id,
        assetId: id,
        related,
        example,
        table,
        version,
        csv: existsSync(join(assets, 'values.csv')),
        rules: question.rules,
        tier: question.tier,
        task: question.task,
        mode: question.mode,
        sources: citationList,
        quotedBook,
        primaryBook: booksMeta?.[quotedBook]?.title ?? booksMeta?.tufte?.title ?? '',
        gallery: galleryOf(workflow),
      };
      const pagesDir = paths.pagesByWorkflow[workflow];
      writeFileSync(join(pagesDir, `${question.id}.mdx`), page({
        title: yaml(question.principle),
        description: yaml(example.after.caption),
        editUrl: yaml(editUrl(relative(repository, source))),
        sidebar: { order: orders.get(question.id) },
      }, `import ChartExample from '../../../../components/ChartExample.astro';\n\n<ChartExample {...${JSON.stringify(props)}} />`));
      return {
        id: question.id,
        assetId: id,
        principle: question.principle,
        page: example.book.page,
        book: question.book,
        tier: question.tier,
        task: question.task,
        mode: question.mode,
        sources: citationList.map(({ book, short, page: p }) => ({ book, short, page: p })),
        question: example.question,
        beforeCaption: example.before.caption,
        afterCaption: example.after.caption,
      };
    });
    return { id, cached, workflow, items };
  } catch (error) {
    throw new Error(`${id} (${source}): ${error.message}`, { cause: error });
  }
}

export async function generateChartExamples(xpd, python, ids) {
  const { books, questions: rawQuestions, owners } = readCatalog(xpd, python, ids);
  const questions = [...rawQuestions].sort(questionComparator(rawQuestions));
  const exampleGalleries = new Map();
  mkdirSync(astro, { recursive: true });
  const staging = mkdtempSync(join(astro, 'chart-stage-'));
  const pagesByWorkflow = Object.fromEntries(
    WORKFLOW_GALLERIES.map(({ workflow, slug }) => [workflow, join(staging, slug)]),
  );
  const paths = { pagesByWorkflow, assets: join(staging, 'assets'), work: join(staging, 'work') };

  try {
    Object.values(pagesByWorkflow).forEach((folder) => mkdirSync(folder));
    mkdirSync(paths.assets);
    mkdirSync(paths.work);
    const version = step(python, [pythonHelper, 'bundle', paths.assets]).trim();
    console.log('Principle | Before findings | Before failed facts | After findings | After failed facts');
    const results = [];
    const workflowOrders = { charts: 0, tables: 0, views: 0 };
    const orders = new Map(questions.map(({ id, primary_workflow }) => [id, ++workflowOrders[primary_workflow]]));
    const byId = new Map(questions.map((question) => [question.id, question]));
    const groups = new Map();
    for (const question of questions) {
      if (ids && !ids.includes(question.id)) continue;
      const owner = owners.get(question.id);
      if (groups.has(owner.source)) continue;
      groups.set(owner.source, { ...owner, members: owner.members.map((id) => byId.get(id)) });
    }
    const jobs = [...groups.values()];
    const workerCount = Math.max(1, Math.min(availableParallelism(), 4, jobs.length));
    const workers = Array.from({ length: workerCount }, () => startPythonWorker(python));
    let cursor = 0;
    try {
      const outcomes = await Promise.allSettled(
        workers.map(async (worker) => {
          while (cursor < jobs.length) {
            const index = cursor;
            cursor += 1;
            results[index] = await generateExample(
              worker,
              jobs[index],
              books,
              paths,
              xpd,
              version,
              orders,
            );
          }
        }),
      );
      const failure = outcomes.find(({ status }) => status === 'rejected');
      if (failure) throw failure.reason;
    } finally {
      await Promise.all(workers.map((worker) => worker.close()));
    }
    const rendered = results.filter(({ cached }) => !cached).map(({ id }) => id);
    console.log(`Presentation gallery cache: ${results.length - rendered.length} hits, ${rendered.length} renders${rendered.length === 1 ? ` (${rendered[0]})` : ''}`);
    const itemsByWorkflow = { charts: [], tables: [], views: [] };
    for (const { workflow, items } of results) itemsByWorkflow[workflow].push(...items);
    for (const { workflow, slug, title, sidebarLabel, description } of WORKFLOW_GALLERIES) {
      const items = itemsByWorkflow[workflow].sort((a, b) => orders.get(a.id) - orders.get(b.id));
      for (const { id } of items) exampleGalleries.set(id, slug);
      const intro = description(items.length);
      writeFileSync(join(pagesByWorkflow[workflow], 'index.mdx'), page({
        title: yaml(title),
        description: yaml(intro),
        editUrl: false,
        sidebar: { label: sidebarLabel, order: 0 },
      }, `import ChartGallery from '../../../../components/ChartGallery.astro';\n\n<ChartGallery {...${JSON.stringify({ items, version, gallerySlug: slug, intro })}} />`));
    }
    const targets = [
      ...WORKFLOW_GALLERIES.map(({ workflow, slug }) => [
        pagesByWorkflow[workflow],
        join(website, 'src', 'content', 'docs', 'guides', slug),
      ]),
      [paths.assets, join(website, 'public', 'chart-examples')],
      [paths.work, join(astro, 'chart-examples')],
    ];
    for (const [folder, target] of targets) {
      rmSync(target, { recursive: true, force: true });
      renameSync(folder, target);
    }
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
  return exampleGalleries;
}

if (process.argv[1] && resolve(process.argv[1]) === script) {
  const { values } = parseArgs({ options: { id: { type: 'string', multiple: true }, xpd: { type: 'string' }, python: { type: 'string' } } });
  if (!values.xpd || !values.python) throw new Error('usage: chart-examples.mjs [--id <id>] --xpd <binary> --python <interpreter>');
  await generateChartExamples(resolve(values.xpd), resolve(values.python), values.id);
}
