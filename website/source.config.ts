import { metaSchema, pageSchema } from 'fumadocs-core/source/schema';
import { remarkCodeTab } from 'fumadocs-core/mdx-plugins';
import { defineConfig, defineDocs } from 'fumadocs-mdx/config';
import { remarkPeleMermaid } from './shell/pele-remark.mjs';

type MdastNode = {
  type?: string;
  meta?: string;
  children?: MdastNode[];
};

function visitCode(node: MdastNode, cb: (node: MdastNode) => void) {
  if (!node || typeof node !== 'object') return;
  if (node.type === 'code') {
    cb(node);
    return;
  }
  if (Array.isArray(node.children)) {
    for (const child of node.children) visitCode(child, cb);
  }
}

function remarkNormalizeCodeMeta() {
  return (tree: MdastNode) => {
    visitCode(tree, (node: MdastNode) => {
      if (typeof node.meta === 'string' && node.meta.includes('showLineNumbers')) {
        node.meta = node.meta.replace(/\bshowLineNumbers\b/g, 'lineNumbers');
      }
    });
  };
}

export const docs = defineDocs({
  dir: 'src/content/docs',
  docs: {
    schema: pageSchema.passthrough(),
    postprocess: {
      includeProcessedMarkdown: true,
    },
  },
  meta: {
    schema: metaSchema,
  },
});

export default defineConfig({
  mdxOptions: {
    remarkPlugins: [remarkNormalizeCodeMeta, remarkCodeTab, remarkPeleMermaid],
  },
});
