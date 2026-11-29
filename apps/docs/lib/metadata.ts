import type { Metadata } from 'next';

export const siteDescription =
  'Guides and references for syncing the watches India wears through one open-source Rust core.';

interface PageSummary {
  title: string;
  description: string;
  url: string;
  imageUrl: string;
  type: 'website' | 'article';
}

export function buildPageMetadata({ title, description, url, imageUrl, type }: PageSummary): Metadata {
  return {
    description,
    alternates: { canonical: url },
    openGraph: {
      type,
      url,
      title,
      description,
      siteName: 'Blerivo docs',
      locale: 'en_IN',
      images: { url: imageUrl, width: 1200, height: 630, alt: title },
    },
  };
}
