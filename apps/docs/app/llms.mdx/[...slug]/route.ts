import { notFound } from 'next/navigation';
import { renderMarkdown, source } from '@/lib/source';

export const revalidate = false;

export async function GET(_request: Request, context: RouteContext<'/llms.mdx/[...slug]'>) {
  const { slug } = await context.params;
  const page = source.getPage(slug);
  if (!page) notFound();
  return new Response(await renderMarkdown(page), { headers: { 'Content-Type': 'text/markdown; charset=utf-8' } });
}

export function generateStaticParams() {
  return source.generateParams();
}
