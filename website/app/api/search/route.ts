import { createFromSource } from 'fumadocs-core/search/server';
import { source } from '@/lib/source';

export const revalidate = false;

export const { staticGET: GET } = createFromSource(source, {
  async buildIndex(page) {
    const isRulePage = page.slugs[0] === 'rules' && page.slugs.length >= 2;
    return {
      id: page.url,
      url: page.url,
      title: page.data.title,
      description: page.data.description,
      structuredData: isRulePage
        ? { headings: [], contents: [] }
        : await page.data.structuredData(),
    };
  },
});
