import type { APIRoute } from 'astro';
import { liveProtocolCount, readingCoverage, readingCoveragePercent } from '../coverage';
import { links } from '../links';
import { platforms, type Platform } from '../platforms';

function formatPlatform({ name, foundIn, syncs, streams, note }: Platform) {
  const live = streams.length > 0 ? ` Streams live: ${streams.join(', ')}.` : '';
  const caveat = note ? ` ${note}` : '';
  return `- ${name}: found in ${foundIn}. Readings: ${syncs.join(', ')}.${live}${caveat}`;
}

const summary = `# Blerivo

> Blerivo is an India-first, open-source (Apache-2.0) connectivity layer for smartwatches. A clean-room Rust core holds sans-IO sync sessions for ${platforms.length} OEM watch protocols behind India’s popular smartwatches, ${liveProtocolCount} of which also stream live readings. Your app performs the Bluetooth; Blerivo says what to send and turns every reply into one vendor-agnostic data model.

Blerivo is in development and built by Vestcodes. Kotlin, Swift, Flutter and React Native SDKs are generated from the Rust core; none is on a package registry yet, so build them from the repository. Blerivo is not affiliated with or endorsed by any watch brand; brand names describe compatibility only.

## Docs

- [Documentation](${links.docs}/): guides, concepts and a reference page for every protocol
- [Docs index for LLMs](${links.docs}/llms.txt): every docs page, with links to Markdown
- [Reading types](${links.readings}): every reading type, its unit, and ECG recordings
- [Coverage](${links.coverage}): which readings each protocol syncs and what the rest waits on
- [Source code](${links.repository}): the Rust core, the SDKs and the docs

## Protocols

The protocols sync ${readingCoverage.synced} of the ${readingCoverage.recorded} readings they record, about ${readingCoveragePercent}%.

${platforms.map(formatPlatform).join('\n')}

## Optional

- [Contributing](${links.contributing})
- [Security policy](${links.security})
- [Vestcodes open source](${links.vestcodes})
`;

export const GET: APIRoute = () =>
  new Response(summary, { headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
