import type { Metadata } from 'next';
import Link from 'next/link';
import { TerminalDemo } from '@/components/terminal-demo';
import { links } from '@/lib/links';
import { buildPageMetadata, siteDescription } from '@/lib/metadata';
import { ogImageUrl, source } from '@/lib/source';
import { buildWebsiteData, serializeStructuredData } from '@/lib/structured-data';

const title = 'Blerivo docs · Smartwatch protocols, SDKs and guides';

export const metadata: Metadata = {
  title: { absolute: title },
  ...buildPageMetadata({ title, description: siteDescription, url: '/', imageUrl: ogImageUrl(), type: 'website' }),
};

const tasks = [
  {
    title: 'Build',
    links: [
      ['Build Blerivo from source', '/get-started/build-from-source'],
      ['Run a sync session', '/concepts/sessions'],
      ['Keep saved state per watch', '/concepts/saved-state'],
    ],
  },
  {
    title: 'Sync',
    links: [
      ['Find your watch’s protocol', '/protocols'],
      ['See what each watch syncs', '/reference/coverage'],
      ['Read samples', '/concepts/readings'],
      ['Merge sources into one timeline', '/concepts/merge'],
    ],
  },
  {
    title: 'Developers',
    links: [
      ['Pick an SDK', '/sdks/kotlin'],
      ['Follow the clean-room rules', '/contributing/clean-room'],
      ['Add a driver', '/contributing/adding-a-driver'],
    ],
  },
] as const;

const sections = [
  { title: 'Concepts', folder: 'concepts' },
  { title: 'SDKs', folder: 'sdks' },
  { title: 'Protocols', folder: 'protocols' },
  { title: 'Reference', folder: 'reference' },
  { title: 'Contributing', folder: 'contributing' },
] as const;

function pagesIn(folder: string) {
  return source.getPages().filter((page) => page.slugs[0] === folder && page.slugs.length === 2);
}

export default function HomePage() {
  return (
    <main className="flex-1">
      <script
        type="application/ld+json"
        dangerouslySetInnerHTML={{ __html: serializeStructuredData(buildWebsiteData(siteDescription)) }}
      />
      <section className="relative overflow-hidden border-b">
        <div className="dot-field absolute inset-0" aria-hidden="true" />
        <div className="relative mx-auto grid max-w-6xl items-center gap-12 px-6 py-16 lg:grid-cols-2 lg:py-24">
          <div>
            <h1 className="text-4xl font-semibold tracking-tight md:text-5xl">Blerivo documentation</h1>
            <p className="mt-4 max-w-xl text-lg text-fd-muted-foreground">
              Guides and references for syncing the watches India wears through one open-source Rust core, with SDKs
              for Kotlin, Swift, Flutter and React Native.
            </p>
            <div className="mt-8 flex flex-wrap items-center gap-6">
              <Link
                href="/get-started"
                className="rounded-md bg-fd-primary px-4 py-2.5 text-sm font-medium text-fd-primary-foreground transition-opacity hover:opacity-85"
              >
                Get started with Blerivo →
              </Link>
              <Link href="/protocols" className="text-sm font-medium underline-offset-4 hover:underline">
                Browse the protocols →
              </Link>
            </div>
          </div>
          <TerminalDemo />
        </div>
      </section>

      <div className="mx-auto max-w-6xl px-6 py-16">
        <div className="grid gap-10 md:grid-cols-3">
          {tasks.map((task) => (
            <div key={task.title}>
              <h2 className="font-semibold">{task.title}</h2>
              <ul className="mt-4 space-y-2.5">
                {task.links.map(([label, href]) => (
                  <li key={href}>
                    <Link href={href} className="underline-offset-4 hover:underline">
                      {label}
                    </Link>
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </div>

        <h2 className="mt-20 text-2xl font-semibold tracking-tight">Browse by topic</h2>
        {sections.map((section) => (
          <section key={section.folder} className="mt-10">
            <h3 className="border-b pb-3 text-sm text-fd-muted-foreground">{section.title}</h3>
            <ul className="mt-5 grid gap-x-8 gap-y-5 sm:grid-cols-2 lg:grid-cols-3">
              {pagesIn(section.folder).map((page) => (
                <li key={page.url}>
                  <Link href={page.url} className="font-medium underline-offset-4 hover:underline">
                    {page.data.title}
                  </Link>
                  <p className="mt-0.5 text-sm text-fd-muted-foreground">{page.data.description}</p>
                </li>
              ))}
            </ul>
          </section>
        ))}
      </div>

      <footer className="border-t">
        <div className="mx-auto flex max-w-6xl flex-wrap justify-between gap-4 px-6 py-8 text-sm text-fd-muted-foreground">
          <p>
            Need help?{' '}
            <Link href={links.issues} className="text-fd-foreground underline underline-offset-4">
              Open an issue
            </Link>
            .
          </p>
          <p>
            Apache-2.0 · Built by{' '}
            <Link href={links.vestcodes} className="text-fd-foreground underline underline-offset-4">
              Vestcodes
            </Link>{' '}
            · Not affiliated with any watch brand.
          </p>
        </div>
      </footer>
    </main>
  );
}
