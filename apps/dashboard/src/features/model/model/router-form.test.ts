import { describe, expect, it } from 'vitest';
import type { FallbackList } from '@/shared/api/schemas';
import {
  fromFallbackRows,
  routerDefaults,
  toFallbackRows,
  toRouterPayload,
} from './router-form';

describe('fallback rows', () => {
  it('round-trip the list of one-key maps', () => {
    const list: FallbackList = [
      { 'gpt-4o': ['claude', 'mini'] },
      { '*': ['mini'] },
    ];
    const rows = toFallbackRows(list);
    expect(rows).toEqual([
      { model: 'gpt-4o', fallbacks: ['claude', 'mini'] },
      { model: '*', fallbacks: ['mini'] },
    ]);
    expect(fromFallbackRows(rows)).toEqual(list);
  });

  it('drop rows with no model or no fallbacks', () => {
    expect(
      fromFallbackRows([
        { model: '', fallbacks: ['x'] },
        { model: 'a', fallbacks: [] },
        { model: 'b', fallbacks: ['c'] },
      ]),
    ).toEqual([{ b: ['c'] }]);
  });
});

describe('router form', () => {
  const settings = {
    num_retries: 2,
    allowed_fails: 3,
    cooldown_time: 5,
    fallbacks: [{ a: ['b'] }],
    context_window_fallbacks: [],
    content_policy_fallbacks: [],
  };

  it('edits numbers as text and sends them back as numbers', () => {
    const values = routerDefaults(settings);
    expect(values.num_retries).toBe('2');
    expect(
      toRouterPayload({ ...values, num_retries: '0', cooldown_time: '30' }),
    ).toEqual({
      ...settings,
      num_retries: 0,
      cooldown_time: 30,
      prefix: { enabled: false, max_cached_blocks: 0, per_key: false },
    });
  });

  it('round-trips prefix.enabled and prefix.max_cached_blocks byte-identically', () => {
    // The 0 bound: enabled true/false at max_cached_blocks 0 round-trips unchanged.
    for (const enabled of [true, false]) {
      const bound = { ...settings, prefix: { enabled, max_cached_blocks: 0 } };
      const once = routerDefaults(bound);
      expect(routerDefaults(toRouterPayload(once))).toEqual(once);
    }
    // A nonzero bound round-trips too, and an absent prefix defaults to the 0 bound.
    const nonzero = { ...settings, prefix: { enabled: true, max_cached_blocks: 7 } };
    const once = routerDefaults(nonzero);
    expect(routerDefaults(toRouterPayload(once))).toEqual(once);
    expect(routerDefaults(settings).prefix).toEqual({ enabled: false, max_cached_blocks: '0', per_key: false });
  });
});
