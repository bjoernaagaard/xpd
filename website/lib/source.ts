import { metaSchema, pageSchema } from 'fumadocs-core/source/schema';
import { loader } from 'fumadocs-core/source';
import { defineDocs } from 'fumadocs-mdx/macro';

const docs = defineDocs({
  dir: 'src/content/docs',
  docs: { schema: pageSchema.passthrough() },
  meta: { schema: metaSchema },
});

export const source = loader({
  baseUrl: '/',
  source: docs.toFumadocsSource(),
});
