import { afterEach, expect, test, vi } from 'vitest';
import { day } from '../src/lib/format';
import { readable } from '../src/lib/series';

afterEach(() => void vi.unstubAllEnvs());

test('the day is the one on the calendar of the reader', () => {
  const at = Date.UTC(2026, 11, 30, 18, 30);
  vi.stubEnv('TZ', 'Asia/Kathmandu');
  expect(day(at)).toBe('2026-12-31');
  vi.stubEnv('TZ', 'America/Los_Angeles');
  expect(day(at)).toBe('2026-12-30');
});

test('a number is written over its bar only where it does not run into the next one', () => {
  expect(readable([34, 0, 5, 5], 12)).toEqual([true, false, true, true]);
  expect(readable([222, 222, 0, 222], 12)).toEqual([false, true, false, false]);
  expect(readable([222, 222, 0, 222], 30)).toEqual([true, true, false, true]);
});
