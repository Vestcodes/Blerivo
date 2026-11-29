import { RootProvider } from 'fumadocs-ui/provider/next';
import { GeistMono } from 'geist/font/mono';
import { GeistSans } from 'geist/font/sans';
import type { Metadata } from 'next';
import type { ReactNode } from 'react';
import { links } from '@/lib/links';
import { siteDescription } from '@/lib/metadata';
import './global.css';

export const metadata: Metadata = {
  metadataBase: new URL(links.site),
  title: { template: '%s · Blerivo docs', default: 'Blerivo docs' },
  description: siteDescription,
  icons: { icon: '/favicon.svg' },
  robots: { 'max-image-preview': 'large' },
  twitter: { card: 'summary_large_image' },
};

export default function RootLayout({ children }: { children: ReactNode }) {
  return (
    <html lang="en-IN" className={`${GeistSans.variable} ${GeistMono.variable}`} suppressHydrationWarning>
      <body className="flex min-h-screen flex-col">
        <RootProvider>{children}</RootProvider>
      </body>
    </html>
  );
}
