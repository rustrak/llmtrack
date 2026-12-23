import type { useFormatter } from 'use-intl';

const MINUTE_MS = 60_000;

export const iso = (ms: number) => new Date(ms).toISOString();

/** An exact period, both ISO timestamps. */
export interface Period {
  since: string;
  until: string;
}

/** Minutes ahead of UTC at an instant, in some zone. */
type OffsetAt = (ms: number) => number;

/** The offsets of the reader's zone, read off the formatter that knows it. */
export function offsetOf(
  format: Pick<ReturnType<typeof useFormatter>, 'dateTime'>,
): OffsetAt {
  return (ms) => {
    // "10/7/2026, GMT+02:00"; plain "GMT" at zero.
    const text = format.dateTime(new Date(ms), {
      // Its types only know the older two styles.
      timeZoneName: 'longOffset' as 'long',
    });
    const match = /([+\-−])(\d{2}):(\d{2})/.exec(text);
    if (!match) return 0;
    const minutes = Number(match[2]) * 60 + Number(match[3]);
    return match[1] === '+' ? minutes : -minutes;
  };
}

/** An instant as a `datetime-local` value, to the second. */
export function toWallTime(instant: string, offsetAt: OffsetAt): string {
  const ms = Date.parse(instant);
  return iso(ms + offsetAt(ms) * MINUTE_MS).slice(0, 19);
}

/** A `datetime-local` value as an instant; `null` while it is incomplete. */
export function fromWallTime(wall: string, offsetAt: OffsetAt): string | null {
  const asUtc = Date.parse(`${wall}Z`);
  if (Number.isNaN(asUtc)) return null;
  // The offset of the instant, not of the same digits in UTC: the second
  // look settles the hours around a clock change.
  const guess = asUtc - offsetAt(asUtc) * MINUTE_MS;
  return iso(asUtc - offsetAt(guess) * MINUTE_MS);
}

/** What keeps two typed ends from being a period. */
export type PeriodProblem = 'incomplete' | 'order' | 'long';

/** Two `datetime-local` values as a period, or what is wrong with them. */
export function typedPeriod(
  from: string,
  to: string,
  offsetAt: OffsetAt,
  maxMs = Number.POSITIVE_INFINITY,
): Period | PeriodProblem {
  const since = fromWallTime(from, offsetAt);
  const until = fromWallTime(to, offsetAt);
  if (!since || !until) return 'incomplete';
  const length = Date.parse(until) - Date.parse(since);
  if (length <= 0) return 'order';
  return length > maxMs ? 'long' : { since, until };
}
