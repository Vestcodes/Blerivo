import type { MetadataRoute } from 'next';
import { links } from '@/lib/links';
import { source } from '@/lib/source';

export default function sitemap(): MetadataRoute.Sitemap {
  const paths = ['/', ...source.getPages().map((page) => page.url)];
  return paths.map((path) => ({ url: new URL(path, links.site).href }));
}
