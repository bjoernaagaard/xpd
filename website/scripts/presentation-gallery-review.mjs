const smallDataChartAllowed = new Set([
  'bar-erase',
  'craft',
  'horizontal-type',
  'map-area',
  'redundant-ink',
  'type-case',
  'uniform-notes-to-caption',
]);

function required(facts, path, accepts) {
  const value = path.split('.').reduce((parent, key) => parent?.[key], facts);
  if (!accepts(value)) throw new Error(`missing required measurement ${path}`);
  return value;
}

const positive = (value) => Number.isFinite(value) && value > 0;
const strings = (value) => Array.isArray(value) && value.every((item) => typeof item === 'string');
const string = (value) => typeof value === 'string';
const fuelEconomyUnit = /\b(?:miles per gallon|mpg)\b/i;
const deadline = /\b(?:19|20)\d\d\b/;

const predicates = {
  'horizontal-shape': (_, facts) => [
    ['wide canvas', required(facts, 'canvas.width', positive) > required(facts, 'canvas.height', positive)],
  ],
  labels: (_, facts) => [
    ['fuel economy unit', required(facts, 'text.axis_titles', strings).some((title) => fuelEconomyUnit.test(title))],
    ['deadline annotations', required(facts, 'text.annotations', strings).filter((note) => deadline.test(note)).length >= 2],
  ],
  'data-positioned-labels': (_, facts) => {
    const annotations = required(facts, 'text.annotations', strings);
    return [
      ['numeric annotations', annotations.filter((note) => /\d/.test(note)).length >= 2],
      ['fractional annotation', annotations.some((note) => /\d(?:[.,]\d|\s*\/\s*\d|\s*½)/.test(note))],
    ];
  },
  'table-caption-and-source': (_, facts) => [
    ['table title', required(facts, 'text.title', string).trim().length > 0],
    ['percent units', [...required(facts, 'table-structure.headers', strings), ...(facts['table-structure'].spanners ?? [])].some((header) => /%|percent/i.test(header))],
  ],
  'many-numbers': (variant, facts, beforeFacts) => {
    const beforeDensity = required(beforeFacts, 'values.per_square_inch', Number.isFinite);
    const density = required(facts, 'values.per_square_inch', Number.isFinite);
    return [['greater value density', variant === 'after' && density > beforeDensity]];
  },
};

const twoPointAllowed = new Set(['deflate-money', 'lie-factor']);
const pageSupplied = new Set(['missing-title', 'missing-source', 'table-missing-title', 'table-missing-source']);

function unexpectedAfterFindings(members, findings) {
  const allowSmall = members.some(({ id }) => smallDataChartAllowed.has(id));
  const allowTwoPoint = members.some(({ id }) => twoPointAllowed.has(id));
  const answered = new Set(members.flatMap((member) => member.finding_kinds));
  return findings.filter(
    ({ kind }) =>
      !(allowSmall && kind === 'small-data-chart') &&
      !(allowTwoPoint && kind === 'missing-context') &&
      !(pageSupplied.has(kind) && !answered.has(kind)),
  );
}

export function validateReview(members, variants, shared) {
  for (const question of members) validateMember(question, variants, members, shared);
}

function validateMember(question, variants, members, shared) {
  const kinds = new Set(question.finding_kinds);
  const predicate = predicates[question.id];
  const results = Object.entries(variants).map(([variant, report]) => {
    const facts = report.read.facts.figures[0].facts;
    const failed = (predicate?.(variant, facts, variants.before.read.facts.figures[0].facts) ?? [])
      .filter(([, passed]) => !passed)
      .map(([name]) => name);
    const relevant = report.findings.filter(({ kind }) => kinds.has(kind));
    const unexpected = variant === 'after' ? unexpectedAfterFindings(members, report.findings) : [];
    const colorFailure = report.findings.some(({ kind }) => kind === 'cvd-collision');
    const expectedColorFailure = members.some(({ id }) => id === 'color-deficient') && variant === 'before';
    if (colorFailure !== expectedColorFailure) throw new Error(`${variant} color gate: ${JSON.stringify(report.findings)}`);
    return { failed, relevant, unexpected };
  });
  const [before, after] = results;
  const measured = kinds.size > 0 || Boolean(predicate);
  const counts = [before.relevant.length, before.failed.length, after.unexpected.length, after.failed.length];
  const judgment = measured ? '' : ` | Judgment. ${question.look}`;
  console.log(`${question.id} | ${counts.join(' | ')}${judgment}`);
  const missing = (question.workflow_finding_kinds ?? [...kinds]).filter((kind) => !before.relevant.some((finding) => finding.kind === kind));
  if (shared && (missing.length || after.relevant.length || (predicate && !before.failed.length))) {
    throw new Error(`${question.id} failed the review contract: missing before kinds ${JSON.stringify(missing)}, retained after findings ${JSON.stringify(after.relevant)}`);
  }
  if ((measured && !counts[0] && !counts[1]) || counts[2] || counts[3]) {
    throw new Error(`before or after failed the review contract: ${JSON.stringify({ before, after, reports: Object.values(variants).map(({ findings }) => findings) })}`);
  }
}
