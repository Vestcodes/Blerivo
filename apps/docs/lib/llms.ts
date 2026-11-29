import { llms } from 'fumadocs-core/source';
import { links } from './links';
import { renderMarkdown, source } from './source';

export const docsForAgents = llms(source, {
  renderPage: renderMarkdown,
  renderUrl: (item) => new URL(`/llms.mdx${item.url}`, links.site).href,
});
