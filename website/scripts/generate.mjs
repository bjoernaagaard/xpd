// Builds xpd once and generates all rule, command and MCP documentation pages from that binary.

import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

import { buildXpd } from './exec.mjs';
import { lintDocs } from './prose-lint.mjs';
import { generateReference } from './reference.mjs';
import { generateRules } from './rules.mjs';

const repository = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const { values } = parseArgs({ options: { 'chart-id': { type: 'string', multiple: true }, 'tufte-id': { type: 'string', multiple: true } } });
lintDocs(repository);
const xpd = buildXpd(repository);
generateRules(xpd, await generateReference(xpd, values['chart-id'] ?? values['tufte-id']));
