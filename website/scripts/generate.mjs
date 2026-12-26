// Gap: orchestrates Fumadocs reference and rule page generation from the compiled xpd binary; Fumadocs has no built-in Rust CLI/MCP doc generator.
// Upstream: https://github.com/fuma-nama/fumadocs
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { buildXpd } from './exec.mjs';
import { generateReference } from './reference.mjs';
import { generateRules } from './rules.mjs';

const repository = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const xpd = buildXpd(repository);
await generateReference(xpd);
generateRules(xpd);
