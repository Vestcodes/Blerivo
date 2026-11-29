import { links } from './links';
import { type DocsPage, ogImageUrl, source } from './source';

const vestcodes = {
  '@type': 'Organization',
  '@id': 'https://www.vestcodes.com/#organization',
  name: 'Vestcodes',
  url: 'https://www.vestcodes.com',
};
const vestcodesReference = { '@id': vestcodes['@id'] };
const softwareReference = { '@id': `${links.website}/#software` };
const websiteId = `${links.site}/#website`;

const toAbsoluteUrl = (path: string) => new URL(path, links.site).href;

function findSection(page: DocsPage) {
  if (page.slugs.length < 2) return [];
  const sectionUrl = `/${page.slugs[0]}`;
  const folder = source
    .getPageTree()
    .children.find(
      (node) => node.type === 'folder' && node.children.some((child) => child.type === 'page' && child.url === sectionUrl),
    );
  return folder ? [{ name: String(folder.name), url: sectionUrl }] : [];
}

export function buildWebsiteData(description: string) {
  return {
    '@context': 'https://schema.org',
    '@graph': [
      vestcodes,
      {
        '@type': 'WebSite',
        '@id': websiteId,
        url: toAbsoluteUrl('/'),
        name: 'Blerivo docs',
        description,
        inLanguage: 'en-IN',
        publisher: vestcodesReference,
        about: softwareReference,
      },
    ],
  };
}

export function buildArticleData(page: DocsPage) {
  const pageUrl = toAbsoluteUrl(page.url);
  const trail = [{ name: 'Docs', url: '/' }, ...findSection(page), { name: page.data.title, url: page.url }];

  return {
    '@context': 'https://schema.org',
    '@graph': [
      {
        '@type': 'TechArticle',
        '@id': `${pageUrl}#article`,
        headline: page.data.title,
        description: page.data.description,
        url: pageUrl,
        image: toAbsoluteUrl(ogImageUrl(page)),
        inLanguage: 'en-IN',
        isPartOf: { '@id': websiteId },
        about: softwareReference,
        author: vestcodesReference,
        publisher: vestcodesReference,
      },
      {
        '@type': 'BreadcrumbList',
        itemListElement: trail.map((crumb, index) => ({
          '@type': 'ListItem',
          position: index + 1,
          name: crumb.name,
          item: toAbsoluteUrl(crumb.url),
        })),
      },
    ],
  };
}

export function serializeStructuredData(structuredData: object) {
  return JSON.stringify(structuredData).replace(/</g, '\\u003c');
}
