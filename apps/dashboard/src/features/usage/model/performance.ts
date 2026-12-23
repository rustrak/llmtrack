import type { FilterParams } from '@/shared/lib/filters';
import { iso, type Period } from '@/shared/lib/period';

/** How far back the performance view looks; labelled in the page. */
export const WINDOWS = ['5m', '15m', '1h', '6h', '24h'] as const;
export type PerformanceWindow = (typeof WINDOWS)[number];
export const DEFAULT_WINDOW: PerformanceWindow = '1h';

const SECOND_MS = 1000;
const MINUTE_MS = 60 * SECOND_MS;
const HOUR_MS = 60 * MINUTE_MS;
const SPANS: Record<PerformanceWindow, number> = {
  '5m': 5 * MINUTE_MS,
  '15m': 15 * MINUTE_MS,
  '1h': HOUR_MS,
  '6h': 6 * HOUR_MS,
  '24h': 24 * HOUR_MS,
};
/** The most the server reports on at once. */
export const MAX_MS = 24 * HOUR_MS;

/** The URL's side: a window until now, or an exact period, which wins. */
export interface PeriodParams extends Partial<Period> {
  window?: PerformanceWindow;
}

/** For `validateSearch`: keeps what the server would take, drops the rest. */
export function parsePeriod(search: Record<string, unknown>): PeriodParams {
  const { since, until } = search;
  if (typeof since === 'string' && typeof until === 'string') {
    const length = Date.parse(until) - Date.parse(since);
    if (length > 0 && length <= MAX_MS) return { since, until };
  }
  const window = WINDOWS.find((w) => w === search.window);
  return window ? { window } : {};
}

/** What to ask the server for. */
export function resolvePeriod(
  { window = DEFAULT_WINDOW, since, until }: PeriodParams,
  now = new Date(),
): { from: string; to: string } {
  if (since && until) return { from: since, to: until };
  return { from: iso(now.getTime() - SPANS[window]), to: now.toISOString() };
}

/** A whole UTC day, as the spend view counts them. */
export function dayPeriod(day: string): Period {
  const start = Date.parse(`${day}T00:00:00Z`);
  return { since: iso(start), until: iso(start + 24 * HOUR_MS) };
}

/**
 * The period dragged over, from one bucket to another in either direction,
 * both whole. `null` for a click, which selects nothing.
 */
export function selectPeriod(
  a: string,
  b: string,
  bucketSeconds: number,
): Period | null {
  if (a === b) return null;
  const [first, last] = [Date.parse(a), Date.parse(b)].sort((x, y) => x - y);
  return { since: iso(first), until: iso(last + bucketSeconds * SECOND_MS) };
}

/** The filters of the performance view: the URL's name, then the API's. */
export const PERFORMANCE_FILTERS = {
  team: 'team_id',
  key: 'key_id',
  model: 'model',
  deployment: 'model_id',
  label: 'label_id',
} as const;

export type PerformanceFilterParams = FilterParams<
  (typeof PERFORMANCE_FILTERS)[keyof typeof PERFORMANCE_FILTERS]
>;
