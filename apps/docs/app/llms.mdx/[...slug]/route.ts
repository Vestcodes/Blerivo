import { notFound } from 'next/navigation';
import { source } from '@/lib/source';

export const revalidate = false;

export async function GET(_request: Request, context: RouteContext<'/llms.mdx/[...slug]'>) {
  const { slug } = await context.params;
  const page = source.getPage(slug);
  if (!page) notFound();
  const markdown = `# ${page.data.title}\n\n${await page.data.getText('processed')}`;
  return new Response(markdown, { headers: { 'Content-Type': 'text/markdown; charset=utf-8' } });
}

export function generateStaticParams() {
  return source.generateParams();
}
