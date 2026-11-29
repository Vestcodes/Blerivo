import { HomeLayout } from 'fumadocs-ui/layouts/home';
import type { ReactNode } from 'react';
import { baseOptions } from '@/lib/layout.shared';

const sections = [
  { text: 'Get started', url: '/get-started' },
  { text: 'Concepts', url: '/concepts/sessions' },
  { text: 'SDKs', url: '/sdks/kotlin' },
  { text: 'Protocols', url: '/protocols' },
  { text: 'Contributing', url: '/contributing/clean-room' },
];

export default function Layout({ children }: { children: ReactNode }) {
  return (
    <HomeLayout {...baseOptions()} links={sections}>
      {children}
    </HomeLayout>
  );
}
