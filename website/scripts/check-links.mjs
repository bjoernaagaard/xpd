import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { siteUrl } from '../src/markdown.mjs';

const PAGES_BASE_PATH = siteUrl.pathname.replace(/\/$/, '');
const SITE_ORIGIN = siteUrl.origin;

const LINK_ATTRIBUTE = /(?<![a-zA-Z0-9_-])(?:href|src)="([^"]*)"/g;
const ID_ATTRIBUTE = /\sid="([^"]*)"/g;
const FOLDERS_WITHOUT_PAGE_LINKS = new Set(['_next', 'api', 'llms.mdx', 'pagefind', '_astro']);
const SELF_LINK_OF_NOT_FOUND_PAGE = '/404/';

const decode = (text) =>
  text.replaceAll('&amp;', '&').replaceAll('&#38;', '&').replaceAll('&quot;', '"').replaceAll('&#39;', "'");

function htmlFiles(folder) {
  return readdirSync(folder, { withFileTypes: true }).flatMap((entry) => {
    const path = join(folder, entry.name);
    if (entry.isDirectory()) return FOLDERS_WITHOUT_PAGE_LINKS.has(entry.name) ? [] : htmlFiles(path);
    return entry.name.endsWith('.html') ? [path] : [];
  });
}

/**
 * Splits a link into the site path and the fragment it points to. Returns `undefined` for a link
 * that leaves the site, and `{ outsideBase: true }` for a root-relative link that misses the base.
 */
export function internalTarget(link, pagePath) {
  let url = decode(link.trim());
  if (url.startsWith(`${SITE_ORIGIN}${PAGES_BASE_PATH}/`) || url === `${SITE_ORIGIN}${PAGES_BASE_PATH}`) {
    url = url.slice(SITE_ORIGIN.length);
  }
  if (url === '' || /^[a-z][a-z0-9+.-]*:/i.test(url) || url.startsWith('//')) return undefined;
  const [withoutFragment, fragment = ''] = url.split('#', 2);
  const path = withoutFragment.split('?', 1)[0];
  if (path === '') return { path: pagePath, fragment };
  if (path.startsWith('/')) {
    if (path !== PAGES_BASE_PATH && !path.startsWith(`${PAGES_BASE_PATH}/`)) return { outsideBase: true };
    return { path: path.slice(PAGES_BASE_PATH.length) || '/', fragment };
  }
  return { path: new URL(path, `http://site${pagePath}`).pathname, fragment };
}

function servedFile(site, path) {
  const file = join(site, decodeURIComponent(path));
  if (!existsSync(file)) return undefined;
  if (!statSync(file).isDirectory()) return file;
  const index = join(file, 'index.html');
  return existsSync(index) ? index : undefined;
}

/**
 * Checks every internal link of the built site in `site`. `npm run build` runs this file after
 * `astro build`, so a link to a page, a file or a heading that the site does not have fails
 * `mise run docs`. A link is internal when it is relative, starts with the `base` path of
 * astro.config.mjs, or names the Pages address of the site. The self link of 404.html is skipped,
 * because the host serves 404.html for every missing address.
 */
export function brokenLinks(site) {
  const ids = new Map();
  const idsOf = (file) => {
    if (!ids.has(file)) {
      ids.set(file, new Set([...readFileSync(file, 'utf8').matchAll(ID_ATTRIBUTE)].map((match) => decode(match[1]))));
    }
    return ids.get(file);
  };
  const broken = [];
  const files = htmlFiles(site);
  let checked = 0;
  for (const file of files) {
    const page = relative(site, file);
    const pagePath = `/${page}`;
    const isErrorPage =
      page === '404.html' ||
      page === '404/index.html' ||
      page === '_not-found.html' ||
      page === '_not-found/index.html';
    for (const [, link] of readFileSync(file, 'utf8').matchAll(LINK_ATTRIBUTE)) {
      const target = internalTarget(link, pagePath);
      if (!target || target.path === SELF_LINK_OF_NOT_FOUND_PAGE) continue;
      checked += 1;
      if (target.outsideBase) {
        broken.push({ page, link, reason: `is outside ${PAGES_BASE_PATH}/` });
        continue;
      }
      const served = servedFile(site, target.path);
      if (!served) {
        broken.push({ page, link, reason: 'has no page or file' });
      } else if (
        target.fragment &&
        !(isErrorPage && target.fragment === 'nd-page') &&
        served.endsWith('.html') &&
        !idsOf(served).has(decodeURIComponent(target.fragment))
      ) {
        broken.push({ page, link, reason: `has no heading or element with id "${target.fragment}"` });
      }
    }
  }
  return { broken, checked, pages: files.length };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const site = resolve(process.argv[2] ?? join(dirname(fileURLToPath(import.meta.url)), '..', 'out'));
  const { broken, checked, pages } = brokenLinks(site);
  for (const { page, link, reason } of broken) console.error(`${page}: ${link} ${reason}`);
  if (broken.length) {
    console.error(`Broken internal links: ${broken.length} of ${checked} on ${pages} pages`);
    process.exit(1);
  }
  console.log(`Internal links: ${checked} checked on ${pages} pages, 0 broken`);
}
