export const site = {
  id: 'xpd' as const,
  name: 'xpd',
  version: process.env.NEXT_PUBLIC_DOCS_VERSION,
  domain: 'xpd.dynd.ai',
  origin: (process.env.XPD_DOCS_URL ?? 'https://xpd.dynd.ai').replace(/\/$/, ''),
  tagline: 'Static Python linter, autofixer, and library index for data science and ML.',
  repoUrl: 'https://github.com/bjoernaagaard/xpd',
  branch: 'main',
  accentLight: '#1d4ed8',
  accentDark: '#60a5fa',
};

export function pageMarkdownUrl(slugs: string[]): string {
  return slugs.length === 0
    ? '/llms.mdx/index/content.md'
    : `/llms.mdx/${slugs.join('/')}/content.md`;
}

export function pageSourceUrl(filePath: string, customEditUrl?: string): string {
  if (customEditUrl) return customEditUrl;
  return `${site.repoUrl}/blob/${site.branch}/website/src/content/docs/${filePath}`;
}
