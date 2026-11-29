import { docsForAgents } from '@/lib/llms';

export const revalidate = false;

export function GET() {
  return new Response(docsForAgents.index(), { headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
}
