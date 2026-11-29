import { loader } from 'fumadocs-core/source';
import { docs } from '@/.source/server';

export const source = loader({
  baseUrl: '/',
  source: docs.toFumadocsSource(),
});

export type DocsPage = ReturnType<typeof source.getPages>[number];

export const markdownUrl = (page: DocsPage) => `/llms.mdx/${page.slugs.join('/')}`;

export const ogImageUrl = (page?: DocsPage) => `/og/${[...(page?.slugs ?? []), 'image.png'].join('/')}`;

export async function renderMarkdown(page: DocsPage) {
  return `# ${page.data.title}\n\n${await page.data.getText('processed')}`;
}
