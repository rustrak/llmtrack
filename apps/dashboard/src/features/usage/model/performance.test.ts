import { describe, expect, it } from 'vitest';
import {
  dayPeriod,
  parsePeriod,
  resolvePeriod,
  selectPeriod,
} from './performance';

const now = new Date('2026-10-07T12:00:00Z');
const at = (time: string) => `2026-10-07T${time}.000Z`;

describe('the period', () => {
  it('keeps a valid custom one', () => {
    const period = { since: at('10:00:00'), until: at('10:00:05') };
    expect(parsePeriod(period)).toEqual(period);
    expect(resolvePeriod(period, now)).toEqual({
      from: period.since,
      to: period.until,
    });
  });

  it('drops a custom one the server would refuse', () => {
    for (const [since, until] of [
      [at('10:00:00'), undefined],
      ['nope', at('10:00:00')],
      [at('10:00:00'), at('10:00:00')],
      [at('10:00:01'), at('10:00:00')],
      ['2026-10-05T10:00:00.000Z', at('10:00:00')],
    ]) {
      expect(parsePeriod({ since, until })).toEqual({});
    }
  });

  it('is otherwise a window until now, the last hour by default', () => {
    expect(resolvePeriod(parsePeriod({ window: '5m' }), now)).toEqual({
      from: at('11:55:00'),
      to: at('12:00:00'),
    });
    expect(resolvePeriod(parsePeriod({ window: 'eon' }), now)).toEqual({
      from: at('11:00:00'),
      to: at('12:00:00'),
    });
  });

  it('covers a whole UTC day', () => {
    expect(dayPeriod('2026-10-07')).toEqual({
      since: at('00:00:00'),
      until: '2026-10-08T00:00:00.000Z',
    });
  });
});

describe('dragging over a chart', () => {
  it('takes both end buckets whole, in either direction', () => {
    const range = { since: at('10:00:00'), until: at('10:00:45') };
    expect(
      selectPeriod('2026-10-07T10:00:00Z', '2026-10-07T10:00:30Z', 15),
    ).toEqual(range);
    expect(
      selectPeriod('2026-10-07T10:00:30Z', '2026-10-07T10:00:00Z', 15),
    ).toEqual(range);
  });

  it('is not a click', () => {
    expect(
      selectPeriod('2026-10-07T10:00:00Z', '2026-10-07T10:00:00Z', 15),
    ).toBeNull();
  });
});
