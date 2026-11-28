import { getCollection } from 'astro:content';
import { legacyHtml } from '../../../../legacy.mjs';

export async function getStaticPaths() {
  const docs = await getCollection('docs');
  return docs
    .filter(({ id }) => id.startsWith('guides/chart-examples/') && id !== 'guides/chart-examples')
    .map(({ id }) => {
      const slug = id.slice('guides/chart-examples/'.length);
      return { params: { id: slug }, props: { page: `guides/chart-examples/${slug}/` } };
    });
}

export function GET({ props }) {
  return new Response(
    legacyHtml(import.meta.env.SITE, import.meta.env.BASE_URL, {
      page: props.page,
      fragments: {},
    }),
    { headers: { 'Content-Type': 'text/html; charset=utf-8' } },
  );
}
