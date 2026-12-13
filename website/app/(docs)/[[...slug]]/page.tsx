import {
  DocsBody,
  DocsDescription,
  DocsPage,
  DocsTitle,
} from 'fumadocs-ui/layouts/docs/page';
import { createRelativeLink } from 'fumadocs-ui/mdx';
import type { Metadata } from 'next';
import { notFound } from 'next/navigation';
import { getMDXComponents } from '@/components/mdx';
import { RuleExplorer } from '@/components/RuleExplorer';
import { pageMarkdownUrl, pageSourceUrl, site } from '@/lib/site';
import { source } from '@/lib/source';
import { PageActions } from '@/shell/PageActions';

export default async function Page(props: {
  params: Promise<{ slug?: string[] }>;
}) {
  const params = await props.params;
  const page = source.getPage(params.slug);
  if (!page) notFound();

  const { body: MDX, toc } = await page.data.load();
  const markdownUrl = pageMarkdownUrl(page.slugs);
  const customEdit =
    typeof (page.data as Record<string, unknown>).editUrl === 'string'
      ? ((page.data as Record<string, unknown>).editUrl as string)
      : undefined;
  const isRulesIndex = page.slugs.length === 1 && page.slugs[0] === 'rules';

  return (
    <DocsPage toc={toc} full={page.data.full}>
      <DocsTitle>{page.data.title}</DocsTitle>
      <DocsDescription className="mb-0">{page.data.description}</DocsDescription>
      <PageActions
        markdownUrl={markdownUrl}
        sourceUrl={pageSourceUrl(page.path, customEdit)}
      />
      <DocsBody>
        {isRulesIndex ? <RuleExplorer /> : null}
        <MDX
          components={getMDXComponents({
            a: createRelativeLink(source, page),
          })}
        />
      </DocsBody>
    </DocsPage>
  );
}

export async function generateStaticParams() {
  return source.generateParams();
}

export async function generateMetadata(props: {
  params: Promise<{ slug?: string[] }>;
}): Promise<Metadata> {
  const params = await props.params;
  const page = source.getPage(params.slug);
  if (!page) notFound();

  return {
    title: page.data.title,
    description: page.data.description,
    alternates: { canonical: `${site.origin}${page.url}` },
  };
}
