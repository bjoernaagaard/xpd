import type * as PageTree from 'fumadocs-core/page-tree';
import { source } from './source';

export const DOMAIN_GROUPS = [
  {
    name: 'Dataframes & Arrays',
    packs: ['pandas', 'polars', 'numpy', 'scipy'],
  },
  {
    name: 'Features & Preprocessing',
    packs: ['feature-engineering', 'feature_engine', 'skrub', 'category_encoders', 'optbinning'],
  },
  {
    name: 'ML, Ensembles & Tuning',
    packs: ['sklearn', 'sklego', 'lightgbm', 'xgboost', 'glum', 'quantile_forest', 'optuna', 'optuna_integration', 'skore'],
  },
  {
    name: 'Uncertainty & Explainability',
    packs: ['mapie', 'venn_abers', 'pymc', 'model_diagnostics', 'interpret', 'shap', 'fippy', 'effector'],
  },
  {
    name: 'Time Series & Econometrics',
    packs: ['time-series', 'statsmodels', 'linearmodels', 'arch', 'tslearn', 'coreforecast', 'statsforecast', 'mlforecast', 'hierarchicalforecast', 'utilsforecast'],
  },
  {
    name: 'Optimization, Pipelines & AI',
    packs: ['cvxpy', 'pymoo', 'skfolio', 'plotly', 'hamilton', 'dspy'],
  },
  {
    name: 'Python & Code Quality',
    packs: ['python', 'optimize', 'harden', 'untangle', 'xpd'],
  },
] as const;

/**
 * Builds a compact pack-only sidebar tree (grouping all 47 packs into 7 domain folders)
 * so individual rule pages do not bloat static HTML output.
 */
export function buildSidebarTree(): PageTree.Root {
  const pages = source.getPages();
  const byUrl = new Map(pages.map((p) => [p.url, p]));

  const pageItem = (url: string, fallbackName?: string): PageTree.Item | null => {
    const p = byUrl.get(url);
    if (!p) return null;
    return { type: 'page', name: fallbackName ?? p.data.title, url: p.url };
  };

  const guideOrder = ['audit', 'claude-code', 'mcp', 'editors', 'write-a-rule'];
  const guideItems = guideOrder
    .map((id) => pageItem(`/guides/${id}`))
    .filter((x): x is PageTree.Item => x !== null);

  const packPages = new Map<string, PageTree.Item>();
  for (const p of pages) {
    if (p.slugs.length === 2 && p.slugs[0] === 'rules') {
      packPages.set(p.slugs[1], {
        type: 'page',
        name: p.data.title,
        url: p.url,
      });
    }
  }

  const assigned = new Set<string>();
  const domainFolders: PageTree.Node[] = [];
  for (const group of DOMAIN_GROUPS) {
    const children: PageTree.Node[] = [];
    for (const pack of group.packs) {
      const item = packPages.get(pack);
      if (item) {
        assigned.add(pack);
        children.push(item);
      }
    }
    if (children.length > 0) {
      domainFolders.push({
        type: 'folder',
        name: group.name,
        defaultOpen: false,
        children,
      });
    }
  }

  const extraPacks = [...packPages.entries()]
    .filter(([pack]) => !assigned.has(pack))
    .sort((a, b) => a[0].localeCompare(b[0]))
    .map(([, item]) => item);
  if (extraPacks.length > 0) {
    domainFolders.push({
      type: 'folder',
      name: 'Other Packs',
      defaultOpen: false,
      children: extraPacks,
    });
  }

  const commandItems = pages
    .filter((p) => p.slugs[0] === 'commands')
    .sort((a, b) => (a.slugs.length === 1 ? -1 : b.slugs.length === 1 ? 1 : a.url.localeCompare(b.url)))
    .map((p): PageTree.Item => ({ type: 'page', name: p.data.title, url: p.url }));

  const mcpItems = pages
    .filter((p) => p.slugs[0] === 'mcp')
    .sort((a, b) => (a.slugs.length === 1 ? -1 : b.slugs.length === 1 ? 1 : a.url.localeCompare(b.url)))
    .map((p): PageTree.Item => ({ type: 'page', name: p.data.title, url: p.url }));

  const children: PageTree.Node[] = [];
  const home = pageItem('/', 'Get started');
  if (home) children.push(home);

  if (guideItems.length > 0) {
    children.push({
      type: 'folder',
      name: 'Core guides',
      defaultOpen: true,
      children: guideItems,
    });
  }

  const rulesOverview = pageItem('/rules', 'All rules');
  children.push({
    type: 'folder',
    name: 'Rules',
    defaultOpen: true,
    children: [...(rulesOverview ? [rulesOverview] : []), ...domainFolders],
  });

  if (commandItems.length > 0) {
    children.push({
      type: 'folder',
      name: 'Commands',
      defaultOpen: false,
      children: commandItems,
    });
  }

  if (mcpItems.length > 0) {
    children.push({
      type: 'folder',
      name: 'MCP server',
      defaultOpen: false,
      children: mcpItems,
    });
  }

  return { name: 'xpd', children };
}
