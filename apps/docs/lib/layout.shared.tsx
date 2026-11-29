import type { BaseLayoutProps } from 'fumadocs-ui/layouts/shared';
import { Mark } from '@/components/mark';
import { links } from './links';

export function baseOptions(): BaseLayoutProps {
  return {
    nav: {
      title: (
        <span className="inline-flex items-center gap-2 text-[15px] tracking-tight">
          <Mark className="size-5" />
          <span className="font-semibold">Blerivo</span>
          <span className="font-medium text-fd-muted-foreground">Docs</span>
        </span>
      ),
    },
    githubUrl: links.repository,
  };
}
