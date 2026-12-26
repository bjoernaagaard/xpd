// Gap: builds and resolves the local xpd binary for the Fumadocs generator pipeline; Fumadocs has no built-in Rust binary runner.
// Upstream: https://github.com/fuma-nama/fumadocs
import { execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { resolve } from 'node:path';

export const MAX_BUFFER = 64 * 1024 * 1024;

export const run = (command, args, options = {}) =>
  execFileSync(command, args, {
    encoding: 'utf8',
    maxBuffer: MAX_BUFFER,
    stdio: ['ignore', 'pipe', 'inherit'],
    ...options,
  });

/** Builds the xpd binary from `repository` once and returns its executable path. */
export function buildXpd(repository) {
  if (process.env.XPD_BIN && existsSync(process.env.XPD_BIN)) {
    return resolve(process.env.XPD_BIN);
  }
  const messages = run(
    'cargo',
    ['build', '--locked', '--quiet', '--bin', 'xpd', '--message-format=json-render-diagnostics'],
    { cwd: repository }
  );
  for (const line of messages.split('\n')) {
    if (!line.startsWith('{')) continue;
    const message = JSON.parse(line);
    if (message.reason === 'compiler-artifact' && message.target?.name === 'xpd' && message.executable) {
      return message.executable;
    }
  }
  throw new Error('cargo build named no xpd executable');
}
