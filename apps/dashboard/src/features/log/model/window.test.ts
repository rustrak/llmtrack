import { describe, expect, it } from 'vitest';
import { LOG_WINDOWS, logPeriod, parseWindow, since } from './window';

const now = new Date('2026-10-07T12:00:00Z');

describe('log windows', () => {
  it('start that long before now', () => {
    expect(since('1h', now)).toBe('2026-10-07T11:00:00.000Z');
    expect(since('24h', now)).toBe('2026-10-06T12:00:00.000Z');
    expect(since('7d', now)).toBe('2026-09-30T12:00:00.000Z');
    expect(since('all', now)).toBeUndefined();
  });

  it('default to the last 24 hours', () => {
    expect(parseWindow(undefined)).toBe('24h');
    expect(parseWindow('nonsense')).toBe('24h');
    for (const window of LOG_WINDOWS) expect(parseWindow(window)).toBe(window);
  });

  it('give way to an exact period', () => {
    const from = '2026-10-07T10:00:00.000Z';
    const to = '2026-10-07T10:00:05.000Z';
    expect(logPeriod({ window: '1h', from, to }, now)).toEqual({ from, to });
    for (const bad of [
      { from },
      { from: 'nope', to },
      { from: to, to: from },
    ]) {
      expect(logPeriod({ window: '1h', ...bad }, now)).toEqual({
        from: '2026-10-07T11:00:00.000Z',
      });
    }
  });
});
