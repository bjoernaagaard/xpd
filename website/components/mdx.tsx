import defaultMdxComponents from 'fumadocs-ui/mdx';
import type { MDXComponents } from 'mdx/types';
import { PeleDiagramElement } from '@/shell/Mermaid';
import { RuleExplorer } from './RuleExplorer';

export function getMDXComponents(components?: MDXComponents): MDXComponents {
  return {
    ...defaultMdxComponents,
    'pele-diagram': PeleDiagramElement,
    RuleExplorer,
    ...components,
  };
}
