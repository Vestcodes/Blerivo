import type { SVGProps } from 'react';

export function Mark(props: SVGProps<SVGSVGElement>) {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true" {...props}>
      <circle cx="12" cy="12" r="4.2" fill="currentColor" />
      <circle cx="12" cy="12" r="9.4" fill="none" stroke="currentColor" strokeWidth="2" opacity="0.4" />
    </svg>
  );
}
