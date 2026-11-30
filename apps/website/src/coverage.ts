import { platforms } from './platforms';

export const readingCoverage = { synced: 178, recorded: 179 };

export const readingCoveragePercent = Math.round((readingCoverage.synced / readingCoverage.recorded) * 100);

export const liveProtocolCount = platforms.filter((platform) => platform.streams.length > 0).length;
