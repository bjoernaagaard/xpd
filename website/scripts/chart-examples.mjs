import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { editUrl, page, yaml } from '../src/markdown.mjs';
import { run } from './exec.mjs';
import { proseIssues } from './prose-lint.mjs';
import { validateReview } from './chart-review.mjs';

const script = fileURLToPath(import.meta.url);
const website = resolve(dirname(script), '..');
const repository = dirname(website);
const sources = join(website, 'examples', 'charts');
const astro = join(website, '.astro');
const pythonHelper = join(website, 'scripts', 'chart-example.py');
const variants = ['before', 'after'];
const gallery = 'guides/chart-examples';
const bookOrder = { tufte: 0, cleveland: 1, wilke: 2 };
const shellQuote = (value) => "'" + value.replaceAll("'", "'\\''") + "'";
const step = (command, args) => run(command, args, { cwd: repository, timeout: 60_000 });
const text = (value) => typeof value === 'string' && value.trim().length > 0;

function readCatalog(xpd, ids) {
  const { books, questions } = JSON.parse(step(xpd, ['chart-review', '--questions', '--format', 'json']));
  const files = readdirSync(sources, { withFileTypes: true });
  const names = new Set(files.filter((file) => file.isFile()).map(({ name }) => name));
  const known = new Set(questions.map(({ id }) => id));
  const duplicates = questions.filter(({ id }, index) => questions.findIndex((question) => question.id === id) !== index).map(({ id }) => id);
  const missing = [...known].filter((id) => !names.has(`${id}.py`));
  const extra = files.filter(({ name }) => !names.has(name) || !name.endsWith('.py') || !known.has(name.slice(0, -3))).map(({ name }) => name);
  console.log(`Chart gallery coverage\nmissing: ${JSON.stringify(missing)}\nextra: ${JSON.stringify(extra)}\nduplicates: ${JSON.stringify(duplicates)}`);
  if (extra.length || duplicates.length || (ids ? ids.some((id) => !known.has(id) || missing.includes(id)) : missing.length)) {
    throw new Error('Chart example coverage failed');
  }
  return {
    books,
    questions: ids ? questions.filter(({ id }) => ids.includes(id)) : questions,
  };
}

function readMetadata(python, sections, work, assets, source) {
  const preamble = join(work, 'preamble.py');
  const metadata = join(work, 'metadata.py');
  writeFileSync(preamble, sections[0]);
  writeFileSync(metadata, sections[3]);
  const result = JSON.parse(step(python, [pythonHelper, 'metadata', preamble, metadata, assets]));
  const { example } = result;
  const strings = [example?.source, example?.question, example?.book?.quote,
    ...variants.flatMap((variant) => [example?.[variant]?.caption, example?.[variant]?.summary])];
  if (!strings.every(text) || !Number.isSafeInteger(example.book?.page) || example.book.page <= 0) {
    throw new Error('EXAMPLE needs source, question, book quote and page, and both captions and summaries');
  }
  const issues = proseIssues(`Source. ${strings.join('\n\n')}`, source);
  if (issues.length) throw new Error(issues.join('\n'));
  return result;
}

function measureFigure(xpd, python, variant, file, figure, payload) {
  writeFileSync(payload, step(python, [pythonHelper, 'adapter', figure, join(repository, 'py', 'figure_facts.py'), variant]));
  const report = JSON.parse(step(xpd, ['chart-review', file, '--adapter', `cat ${shellQuote(payload)}`, '--format', 'json', '--limit', '0']));
  const runtime = report.read?.facts;
  const measured = runtime?.figures?.[0];
  if (report.read?.files !== 1 || report.read?.python !== 1 || runtime?.error || runtime?.figures?.length !== 1
    || measured.name !== variant || measured.library !== 'plotly' || measured.unresolved !== null
    || !measured.facts || !Array.isArray(report.findings)) {
    throw new Error(`expected one scanned Python file and one measured Plotly figure: ${JSON.stringify(report)}`);
  }
  return report;
}

function reviewVariant({ xpd, python, variant, sections, work }) {
  const file = join(work, `${variant}.py`);
  const figure = join(work, `${variant}.json`);
  const payload = join(work, `${variant}.adapter.json`);
  const section = sections[variants.indexOf(variant) + 1];
  writeFileSync(file, `${sections[0].trimEnd()}\n\n\n${section.trim()}\n\n\nif __name__ == "__main__":\n    print(make_${variant}(load_data()).to_json())\n`);
  writeFileSync(figure, step(python, [file]));
  return measureFigure(xpd, python, variant, file, figure, payload);
}

function publishFigure({ id, variant, work, assets, xpd, python }) {
  const name = `${variant}.json`;
  const figure = join(work, name);
  const published = join(assets, name);
  if (id !== 'color-deficient' || variant !== 'before') {
    copyFileSync(figure, published);
    return;
  }

  const spec = JSON.parse(readFileSync(figure, 'utf8'));
  const apple = spec.data.find(({ name: traceName }) => traceName === 'AAPL');
  apple.line.dash = 'dash';
  writeFileSync(published, JSON.stringify(spec));
  const report = measureFigure(
    xpd, python, variant, join(work, 'before.py'), published, join(work, 'public-before.adapter.json'),
  );
  if (report.findings.some(({ kind }) => kind === 'red-green-only' || kind === 'cvd-collision')) {
    throw new Error(`public before color gate: ${JSON.stringify(report.findings)}`);
  }
  console.log('color-deficient public before | color gate passed');
}

function compareQuestions(a, b) {
  const bookDiff = (bookOrder[a.book] ?? 9) - (bookOrder[b.book] ?? 9);
  if (bookDiff !== 0) return bookDiff;
  if (a.line && b.line && a.line !== b.line) return a.line - b.line;
  if (a.page !== b.page) return a.page - b.page;
  return a.id.localeCompare(b.id);
}

function generateExample(question, booksMeta, paths, xpd, python, version, order) {
  const { id } = question;
  const source = join(sources, `${id}.py`);
  try {
    const sections = JSON.parse(step(python, [pythonHelper, 'split', source]));
    const work = join(paths.work, id);
    const assets = join(paths.assets, id);
    mkdirSync(work);
    mkdirSync(assets);
    const { example, table } = readMetadata(python, sections, work, assets, source);
    const reports = Object.fromEntries(variants.map((variant) => {
      try {
        return [variant, reviewVariant({ xpd, python, variant, sections, work })];
      } catch (error) {
        throw new Error(`${variant}: ${error.message}`, { cause: error });
      }
    }));
    validateReview(question, reports);
    for (const variant of variants) {
      copyFileSync(join(work, `${variant}.py`), join(assets, `${variant}.py`));
      publishFigure({ id, variant, work, assets, xpd, python });
    }
    const citationList = (question.sources ?? []).map((src) => ({
      book: src.book,
      short: booksMeta?.[src.book]?.short ?? src.book,
      title: booksMeta?.[src.book]?.title ?? src.book,
      page: src.page,
      chapter: src.chapter,
    }));
    const props = {
      id,
      example,
      table,
      version,
      csv: existsSync(join(assets, 'values.csv')),
      rules: question.rules,
      tier: question.tier,
      task: question.task,
      mode: question.mode,
      sources: citationList,
      primaryBook: booksMeta?.[question.book]?.title ?? booksMeta?.tufte?.title ?? '',
    };
    writeFileSync(join(paths.pages, `${id}.mdx`), page({
      title: yaml(question.principle),
      description: yaml(example.after.caption),
      editUrl: yaml(editUrl(`website/examples/charts/${id}.py`)),
      sidebar: { order },
    }, `import ChartExample from '../../../../components/ChartExample.astro';\n\n<ChartExample {...${JSON.stringify(props)}} />`));
    return {
      id,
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
  } catch (error) {
    throw new Error(`${id} (${source}): ${error.message}`, { cause: error });
  }
}

export function generateChartExamples(xpd, python, ids) {
  const { books, questions: rawQuestions } = readCatalog(xpd, ids);
  const questions = [...rawQuestions].sort(compareQuestions);
  const exampleIds = new Set(questions.map(({ id }) => id));
  mkdirSync(astro, { recursive: true });
  const staging = mkdtempSync(join(astro, 'chart-stage-'));
  const paths = { pages: join(staging, 'pages'), assets: join(staging, 'assets'), work: join(staging, 'work') };

  try {
    Object.values(paths).forEach((folder) => mkdirSync(folder));
    const version = step(python, [pythonHelper, 'bundle', paths.assets]).trim();
    console.log('Principle | Before findings | Before failed facts | After findings | After failed facts');
    const items = questions.map((question, index) => generateExample(question, books, paths, xpd, python, version, index + 1));
    writeFileSync(join(paths.pages, 'index.mdx'), page({
      title: yaml('Chart gallery'),
      description: yaml(`Compare before and after Plotly displays for all ${items.length} principles across Tufte, Cleveland, and Wilke.`),
      editUrl: false,
      sidebar: { label: 'All before and after charts', order: 0 },
    }, `import ChartGallery from '../../../../components/ChartGallery.astro';\n\n<ChartGallery {...${JSON.stringify({ items, version })}} />`));
    const targets = [
      [paths.pages, join(website, 'src', 'content', 'docs', gallery)],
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
  return exampleIds;
}

if (process.argv[1] && resolve(process.argv[1]) === script) {
  const { values } = parseArgs({ options: { id: { type: 'string', multiple: true }, xpd: { type: 'string' }, python: { type: 'string' } } });
  if (!values.xpd || !values.python) throw new Error('usage: chart-examples.mjs [--id <id>] --xpd <binary> --python <interpreter>');
  generateChartExamples(resolve(values.xpd), resolve(values.python), values.id);
}
