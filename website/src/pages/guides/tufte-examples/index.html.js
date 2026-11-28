import { legacyHtml } from '../../../legacy.mjs';

export function GET() {
  return new Response(
    legacyHtml(import.meta.env.SITE, import.meta.env.BASE_URL, {
      page: 'guides/chart-examples/',
      fragments: {},
    }),
    { headers: { 'Content-Type': 'text/html; charset=utf-8' } },
  );
}
