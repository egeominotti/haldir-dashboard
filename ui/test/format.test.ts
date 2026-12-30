import { afterEach, expect, test } from 'vitest';
import { day } from '../src/lib/format';
import { readable } from '../src/lib/series';

const zone = process.env.TZ;
afterEach(() => void (process.env.TZ = zone ?? ''));

test('the day is the one on the calendar of the reader', () => {
  const at = Date.UTC(2026, 11, 30, 18, 30);
  process.env.TZ = 'Asia/Kathmandu';
  expect(day(at)).toBe('2026-12-31');
  process.env.TZ = 'America/Los_Angeles';
  expect(day(at)).toBe('2026-12-30');
});

test('a number is written over its bar only where it does not run into the next one', () => {
  expect(readable([34, 0, 5, 5], 12)).toEqual([true, false, true, true]);
  expect(readable([222, 222, 0, 222], 12)).toEqual([false, true, false, false]);
  expect(readable([222, 222, 0, 222], 30)).toEqual([true, true, false, true]);
});
