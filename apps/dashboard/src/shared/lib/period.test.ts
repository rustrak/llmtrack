import { createFormatter } from 'use-intl';
import { describe, expect, it } from 'vitest';
import { fromWallTime, offsetOf, toWallTime, typedPeriod } from './period';

const DAY_MS = 24 * 60 * 60 * 1000;
const now = new Date('2026-10-07T12:00:00Z');

describe('a typed period', () => {
  const madrid = offsetOf(
    createFormatter({ locale: 'es', timeZone: 'Europe/Madrid' }),
  );
  const read = (from: string, to: string, max?: number) =>
    typedPeriod(from, to, madrid, max);

  it('is both ends, in the reader’s zone', () => {
    expect(read('2026-10-07T12:00', '2026-10-07T12:05:30')).toEqual({
      since: '2026-10-07T10:00:00.000Z',
      until: '2026-10-07T10:05:30.000Z',
    });
  });

  it('says what is wrong instead of changing it', () => {
    expect(read('2026-10-07T12:00', '')).toBe('incomplete');
    expect(read('2026-10-07T12:00', '2026-10-07T12:00')).toBe('order');
    expect(read('2026-10-07T12:00', '2026-10-07T11:00')).toBe('order');
    expect(read('2026-10-01T12:00', '2026-10-07T12:00', DAY_MS)).toBe('long');
    // 25 real hours, the night the clocks go back.
    expect(read('2026-10-24T12:00', '2026-10-25T12:00', DAY_MS)).toBe('long');
  });
});

describe('wall time in the reader’s zone', () => {
  const zone = (timeZone: string, locale = 'en') =>
    offsetOf(createFormatter({ locale, timeZone }));

  it('reads the offset in both languages', () => {
    for (const locale of ['en', 'es']) {
      expect(zone('UTC', locale)(+now)).toBe(0);
      expect(zone('Europe/Madrid', locale)(+now)).toBe(120);
      expect(zone('America/St_Johns', locale)(+now)).toBe(-150);
    }
  });

  it('goes to the second and back', () => {
    const madrid = zone('Europe/Madrid');
    expect(toWallTime('2026-10-07T10:00:05.000Z', madrid)).toBe(
      '2026-10-07T12:00:05',
    );
    expect(fromWallTime('2026-10-07T12:00:05', madrid)).toBe(
      '2026-10-07T10:00:05.000Z',
    );
    // Browsers leave out zero seconds.
    expect(fromWallTime('2026-10-07T12:00', madrid)).toBe(
      '2026-10-07T10:00:00.000Z',
    );
    expect(fromWallTime('', madrid)).toBeNull();
  });

  it('survives the hour the clocks change', () => {
    const madrid = zone('Europe/Madrid');
    // 2026-10-25 01:00Z: 03:00 becomes 02:00.
    for (const iso of [
      '2026-10-25T00:30:00.000Z',
      '2026-10-25T02:30:00.000Z',
    ]) {
      const wall = toWallTime(iso, madrid);
      expect(toWallTime(fromWallTime(wall, madrid) as string, madrid)).toBe(
        wall,
      );
    }
    expect(fromWallTime('2026-10-25T04:00:00', madrid)).toBe(
      '2026-10-25T03:00:00.000Z',
    );
  });
});
