import {
  DocsBody,
  DocsDescription,
  DocsPage,
  DocsTitle,
  MarkdownCopyButton,
  ViewOptionsPopover,
} from 'fumadocs-ui/layouts/notebook/page';
import type { Metadata } from 'next';
import { notFound } from 'next/navigation';
import { Effort } from '@/components/effort';
import { getMDXComponents } from '@/components/mdx';
import { links } from '@/lib/links';
import { buildPageMetadata } from '@/lib/metadata';
import { markdownUrl, ogImageUrl, source } from '@/lib/source';
import { buildArticleData, serializeStructuredData } from '@/lib/structured-data';

export default async function Page(props: PageProps<'/[...slug]'>) {
  const { slug } = await props.params;
  const page = source.getPage(slug);
  if (!page) notFound();

  const Body = page.data.body;
  return (
    <DocsPage toc={page.data.toc} tableOfContent={{ style: 'clerk' }}>
      <script
        type="application/ld+json"
        dangerouslySetInnerHTML={{ __html: serializeStructuredData(buildArticleData(page)) }}
      />
      <DocsTitle>{page.data.title}</DocsTitle>
      <DocsDescription className="mb-0">{page.data.description}</DocsDescription>
      <div className="flex flex-row items-center gap-2 border-b pb-6">
        <MarkdownCopyButton markdownUrl={markdownUrl(page)} />
        <ViewOptionsPopover markdownUrl={markdownUrl(page)} githubUrl={`${links.editBase}/${page.path}`} />
      </div>
      {page.data.effort && <Effort {...page.data.effort} />}
      <DocsBody>
        <Body components={getMDXComponents()} />
      </DocsBody>
    </DocsPage>
  );
}

export function generateStaticParams() {
  return source.generateParams();
}

export async function generateMetadata(props: PageProps<'/[...slug]'>): Promise<Metadata> {
  const { slug } = await props.params;
  const page = source.getPage(slug);
  if (!page) notFound();
  return {
    title: page.data.title,
    ...buildPageMetadata({
      title: `${page.data.title} · Blerivo docs`,
      description: page.data.description ?? '',
      url: page.url,
      imageUrl: ogImageUrl(page),
      type: 'article',
    }),
  };
}
