import { questions } from './faq';
import { links } from './links';

const vestcodes = {
  '@type': 'Organization',
  '@id': 'https://www.vestcodes.com/#organization',
  name: 'Vestcodes',
  url: 'https://www.vestcodes.com',
};

interface PageSummary {
  url: string;
  title: string;
  description: string;
  imageUrl: string;
}

export function buildStructuredData({ url, title, description, imageUrl }: PageSummary) {
  const vestcodesReference = { '@id': vestcodes['@id'] };
  const websiteId = `${url}#website`;
  const softwareId = `${url}#software`;

  return {
    '@context': 'https://schema.org',
    '@graph': [
      vestcodes,
      {
        '@type': 'WebSite',
        '@id': websiteId,
        url,
        name: 'Blerivo',
        description,
        inLanguage: 'en-IN',
        publisher: vestcodesReference,
      },
      {
        '@type': ['WebPage', 'FAQPage'],
        '@id': `${url}#webpage`,
        url,
        name: title,
        description,
        inLanguage: 'en-IN',
        isPartOf: { '@id': websiteId },
        about: { '@id': softwareId },
        primaryImageOfPage: { '@type': 'ImageObject', url: imageUrl, width: 1200, height: 630 },
        mainEntity: questions.map(({ question, answer }) => ({
          '@type': 'Question',
          name: question,
          acceptedAnswer: { '@type': 'Answer', text: answer },
        })),
      },
      {
        '@type': 'SoftwareSourceCode',
        '@id': softwareId,
        name: 'Blerivo',
        description,
        url,
        image: imageUrl,
        codeRepository: links.repository,
        license: 'https://www.apache.org/licenses/LICENSE-2.0',
        programmingLanguage: ['Rust', 'Kotlin', 'Swift', 'Dart', 'TypeScript'],
        runtimePlatform: ['Android', 'iOS'],
        isAccessibleForFree: true,
        author: vestcodesReference,
        publisher: vestcodesReference,
      },
    ],
  };
}

export function serializeStructuredData(structuredData: object) {
  return JSON.stringify(structuredData).replace(/</g, '\\u003c');
}
