import type { CSSProperties } from 'react';

interface Line {
  kind: 'command' | 'output' | 'success';
  text: string;
}

const lines: Line[] = [
  { kind: 'command', text: 'pnpm install' },
  { kind: 'output', text: 'Done using pnpm v12' },
  { kind: 'command', text: 'pnpm run ci' },
  { kind: 'success', text: 'Tasks: 16 successful, 16 total' },
  { kind: 'command', text: 'pnpm --filter @blerivo/ffi build' },
  { kind: 'success', text: 'Kotlin and Swift bindings in crates/ffi/dist' },
];

const prefix = { command: '$', output: ' ', success: '✓' } as const;

export function TerminalDemo() {
  return (
    <figure
      className="overflow-hidden rounded-xl border border-white/10 bg-neutral-950 text-[13px] text-neutral-300 shadow-2xl"
      aria-label="Building Blerivo from source in a terminal"
    >
      <figcaption className="flex items-center gap-2 border-b border-white/10 px-4 py-3">
        <span className="flex gap-1.5" aria-hidden="true">
          <span className="size-3 rounded-full bg-neutral-600" />
          <span className="size-3 rounded-full bg-neutral-600" />
          <span className="size-3 rounded-full bg-neutral-600" />
        </span>
        <span className="flex-1 text-center text-xs text-neutral-500">Blerivo — zsh</span>
      </figcaption>
      <pre className="space-y-2 whitespace-pre-wrap break-words px-5 py-5 font-mono leading-relaxed">
        {lines.map((line, index) => (
          <div
            key={line.text}
            className={line.kind === 'command' ? 'terminal-line text-white' : 'terminal-line text-neutral-400'}
            style={{ '--line': index } as CSSProperties}
          >
            <span className="mr-3 select-none text-neutral-500">{prefix[line.kind]}</span>
            {line.text}
          </div>
        ))}
        <div className="terminal-line" style={{ '--line': lines.length } as CSSProperties}>
          <span className="mr-3 select-none text-neutral-500">$</span>
          <span className="inline-block h-4 w-2 translate-y-0.5 bg-white" aria-hidden="true" />
        </div>
      </pre>
    </figure>
  );
}
