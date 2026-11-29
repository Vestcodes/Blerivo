import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { ImageResponse } from 'next/og';
import { notFound } from 'next/navigation';
import { siteDescription } from '@/lib/metadata';
import { source } from '@/lib/source';

export const revalidate = false;
export const dynamicParams = false;

const fontDirectory = join(process.cwd(), 'node_modules/geist/dist/fonts');

async function loadFonts() {
  const [regular, semiBold, mono] = await Promise.all([
    readFile(join(fontDirectory, 'geist-sans/Geist-Regular.ttf')),
    readFile(join(fontDirectory, 'geist-sans/Geist-SemiBold.ttf')),
    readFile(join(fontDirectory, 'geist-mono/GeistMono-Regular.ttf')),
  ]);
  return [
    { name: 'Geist', data: regular, weight: 400 as const },
    { name: 'Geist', data: semiBold, weight: 600 as const },
    { name: 'Geist Mono', data: mono, weight: 400 as const },
  ];
}

export async function GET(_request: Request, context: RouteContext<'/og/[...slug]'>) {
  const { slug } = await context.params;
  const pageSlugs = slug.slice(0, -1);
  const page = pageSlugs.length > 0 ? source.getPage(pageSlugs) : undefined;
  if (pageSlugs.length > 0 && !page) notFound();
  const title = page?.data.title ?? 'Blerivo documentation';
  const description = page?.data.description ?? siteDescription;

  return new ImageResponse(
    <div
      style={{
        display: 'flex',
        flexDirection: 'column',
        justifyContent: 'space-between',
        width: '100%',
        height: '100%',
        padding: '64px 72px',
        background: 'linear-gradient(160deg, #ffffff 0%, #ffffff 50%, #e5e5e5 100%)',
        color: '#000000',
        fontFamily: 'Geist',
      }}
    >
      <div style={{ display: 'flex', alignItems: 'center', gap: 14, fontSize: 32 }}>
        <svg width="40" height="40" viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="12" cy="12" r="4.2" fill="#000000" />
          <circle cx="12" cy="12" r="9.4" fill="none" stroke="#000000" strokeWidth="2" opacity="0.4" />
        </svg>
        <span style={{ fontWeight: 600 }}>Blerivo</span>
        <span style={{ color: '#6b6b6b' }}>Docs</span>
      </div>
      <div style={{ display: 'flex', flexDirection: 'column', gap: 24 }}>
        <div style={{ fontSize: 76, fontWeight: 600, letterSpacing: '-0.035em', lineHeight: 1.05 }}>{title}</div>
        <div style={{ maxWidth: 960, fontSize: 32, lineHeight: 1.35, color: '#6b6b6b' }}>{description}</div>
      </div>
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          fontFamily: 'Geist Mono',
          fontSize: 22,
        }}
      >
        <span>docs.blerivo.xyz</span>
        <span style={{ padding: '8px 14px', background: '#eeeeee', fontSize: 18, textTransform: 'uppercase' }}>
          Apache-2.0 · Open source
        </span>
      </div>
    </div>,
    { width: 1200, height: 630, fonts: await loadFonts() },
  );
}

export function generateStaticParams() {
  const pages = source.getPages().map((page) => ({ slug: [...page.slugs, 'image.png'] }));
  return [{ slug: ['image.png'] }, ...pages];
}
