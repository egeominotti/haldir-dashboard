import { describe, expect, it } from 'vitest';
import { MINUTE } from '../src/lib/format';
import { placeOn, spiral, spiralTime, track } from '../src/lib/spiral';
import { steps, walk } from '../src/lib/story';
import type { ThreatEvent } from '../src/lib/types';

const event = (id: number, ts: number, kind = 'route', node = 'aurora'): ThreatEvent => ({
  id, ts, node, kind, verdict: 'trapped', ip: '203.0.113.1', actor: '203.0.113.1', class: 'ai_agent', layer: 'canary', path: null, offense: 1, canary: null, count: 1, method: null, clue: null,
});

describe('spiral', () => {
  const t = track(spiral(12, 2));
  it('turns inwards with straight corridors that never touch', () => {
    t.corners.forEach(([x, y], i) => {
      const before = t.corners[i - 1];
      if (before) expect(Number(before[0] === x) + Number(before[1] === y)).toBe(1);
    });
    expect(new Set(t.corners.map(String)).size).toBe(t.corners.length);
  });
  it('goes from the exit to the centre at constant speed', () => {
    expect(placeOn(t, 0)).toEqual(t.corners[0]);
    expect(placeOn(t, 1)).toEqual(t.corners.at(-1));
    expect(placeOn(t, 6 / t.total)).toEqual([6, 0]);
    expect(placeOn(t, 7)).toEqual(t.corners.at(-1));
  });
  it('is not stretched by a single long ban', () => {
    const many = Array.from({ length: 20 }, () => 20 * MINUTE);
    expect(spiralTime([...many, 1e9])).toBe(30 * MINUTE);
    expect(spiralTime([])).toBe(30 * MINUTE);
  });
});

describe('story', () => {
  it('joins repeated actions but not across nodes', () => {
    const told = steps([event(1, 1), event(2, 2), event(3, 3, 'route', 'delta'), event(4, 4)]);
    expect(told.map((s) => s.times)).toEqual([2, 1, 1]);
  });
  it('keeps order, stays in its width and drops the oldest first', () => {
    const events = Array.from({ length: 200 }, (_, i) => event(i, i * 100));
    const path = walk(events, 500);
    expect(path.at(-1)?.event.id).toBe(199);
    expect(path.length).toBeLessThan(200);
    path.forEach((p, i) => {
      expect(p.x).toBeGreaterThanOrEqual(0);
      expect(p.x).toBeLessThanOrEqual(500);
      if (i) expect(p.x).toBeGreaterThan(path[i - 1]!.x);
    });
    expect(walk([], 500)).toEqual([]);
    expect(walk([event(1, 5)], 500).map((p) => p.x)).toEqual([0]);
  });
  it('gives a longer step to a longer pause', () => {
    const [a, b, c] = walk([event(1, 0), event(2, 100), event(3, 60_100)], 900);
    expect(c!.x - b!.x).toBeGreaterThan(2 * (b!.x - a!.x));
  });
});
