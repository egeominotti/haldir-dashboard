import { describe, expect, it } from 'vitest';
import { arrange, SIZE } from '../src/lib/arrange';
import { layoutFlow, OTHER } from '../src/lib/flow';
import { few, pause, span } from '../src/lib/format';
import { gapPosition } from '../src/lib/gaps';
import { iso } from '../src/lib/iso';
import { ground, inside, outline } from '../src/lib/skyline';
import { aligned, isCovered, trailing } from '../src/lib/series';
import type { FlowLink, Series, Verdict } from '../src/lib/types';

const link = (kind: string, node: string, verdict: Verdict, count: number): FlowLink => ({ kind, node, verdict, count, layer: 'waf' });

describe('flow', () => {
  const links = [
    link('syntactic_sqli', 'aurora', 'trapped', 50), link('structural_sqli', 'aurora', 'trapped', 10),
    link('syntactic_sqli', 'delta', 'dropped', 5), link('route', 'eco', 'seen', 35),
  ];
  it('keeps every event on both sides of a node', () => {
    const f = layoutFlow(links, 900, 300);
    expect(f.total).toBe(100);
    for (const column of [f.kinds, f.nodes, f.verdicts]) expect(column.reduce((s, b) => s + b.count, 0)).toBe(100);
    for (const node of f.nodes) {
      const total = (side: 'to' | 'from') => f.ribbons.filter((r) => r[side] === node.key).reduce((s, r) => s + r.count, 0);
      expect([total('to'), total('from')]).toEqual([node.count, node.count]);
    }
  });
  it('joins kinds that read the same', () => {
    expect(layoutFlow(links, 900, 300).kinds.map((k) => [k.label, k.count])).toEqual([['SQL injection', 65], ['Opened a decoy page', 35]]);
  });
  it('stays inside its box and groups the long tail last', () => {
    const many = Array.from({ length: 30 }, (_, i) => link(`kind_${i}`, `node_${i % 5}`, 'trapped', 30 - i));
    const f = layoutFlow(many, 900, 300);
    expect(f.kinds).toHaveLength(9);
    expect(f.kinds.at(-1)?.key).toBe(OTHER);
    for (const b of [...f.kinds, ...f.nodes, ...f.verdicts]) {
      expect(b.y).toBeGreaterThanOrEqual(-0.001);
      expect(b.y + b.h).toBeLessThanOrEqual(300.001);
    }
  });
  it('accepts an empty window', () => {
    expect(layoutFlow([], 900, 300)).toMatchObject({ total: 0, ribbons: [] });
  });
});

describe('time', () => {
  const series: Series = {
    from: 0, to: 100, bucket_ms: 10,
    nodes: { a: { covered: [25, 71], trapped: [1, 1, 1, 1, 1, 1, 1, 1, 1, 1], dropped: Array(10).fill(0), seen: Array(10).fill(0) } },
  };
  const a = series.nodes.a!;
  it('knows which buckets have data', () => {
    expect(Array.from({ length: 10 }, (_, i) => isCovered(a, series, i))).toEqual([false, false, true, true, true, true, true, true, false, false]);
  });
  it('adds up the time before a moment', () => {
    expect(trailing(a, series, 50, 30).trapped).toBe(3);
    expect(trailing(a, series, 10, 30).trapped).toBe(1);
  });
  it('does not move the window within a bucket', () => {
    expect(aligned(1001, 1000, 10)).toEqual(aligned(1099, 1000, 10));
    expect(aligned(1001, 1000, 10)).toEqual([100, 1100]);
  });
  it('writes durations plainly', () => {
    expect([span(12_400), span(48 * 60_000), span(270 * 3_600_000), span(3_600_000)]).toEqual(['12s', '48m', '11d 6h', '1h']);
    expect([pause(90), pause(1800), pause(25_000), pause(120_000)]).toEqual(['90 ms', '1.8 s', '25 s', '2m']);
  });
});

it('keeps pauses in order on the axis', () => {
  const places = [0, 90, 150, 1500, 60_000, 9e9].map(gapPosition);
  expect(places).toEqual([...places].sort((x, y) => x - y));
  expect([places[0], places.at(-1)]).toEqual([0, 1]);
});

it('projects like the Haldir documentation', () => {
  const [x, y] = iso(1, 0, 1, 34);
  expect(x).toBeCloseTo(29.44, 1);
  expect(y).toBe(-17);
});

describe('skyline', () => {
  it.each([0, 0.4, 1])('finds the cell under the pointer at fold %s', (k) => {
    const g = ground(1000, 48, 7, k, 90);
    const [x, y] = g.at(20.5, 3.5);
    const [t, n] = g.under(x, y);
    expect(t).toBeCloseTo(20.5);
    expect(n).toBeCloseTo(3.5);
  });
  it('stays inside its box with the tallest tower anywhere', () => {
    for (const rows of [1, 7, 12]) {
      const g = ground(1000, 48, rows, 1, 90);
      for (const [t, n] of [[0, 0], [48, 0], [0, rows], [48, rows]] as const) {
        const [x, y] = g.at(t, n, g.tower);
        expect(x).toBeGreaterThanOrEqual(0);
        expect(x).toBeLessThanOrEqual(910.001);
        expect(y).toBeGreaterThanOrEqual(0);
        expect(g.at(t, n)[1]).toBeLessThanOrEqual(g.height);
      }
    }
  });
  it('knows what is inside a tower', () => {
    const g = ground(1000, 48, 7, 1, 90);
    const shape = outline(g, 10, 2, 80, 0.1);
    const [x, y] = g.at(10.5, 2.5, 60);
    expect(inside(shape, x, y)).toBe(true);
    expect(inside(shape, x + 80, y)).toBe(false);
  });
});

describe('fleet map', () => {
  /** Centre of each name on screen, and how large its letters are. */
  const names = (count: number, across: number, down: number) => {
    const g = arrange(count, across, down);
    const at = g.at.map(([x, y]) => iso(x + SIZE, y + SIZE).map((v) => v * g.scale) as [number, number]);
    return { ...g, names: at, letters: 13 * Math.min(1.7, Math.max(1, 1 / g.scale)) * g.scale };
  };
  it('keeps every name readable and apart, however many there are', () => {
    for (const count of [1, 5, 12, 24, 40, 60, 120, 240]) {
      for (const [across, down] of [[870, 300], [1500, 480], [560, 260]] as const) {
        const g = names(count, across, down);
        const what = `${count} on ${across}x${down}`;
        expect(g.at, what).toHaveLength(count);
        expect(g.letters, what).toBeGreaterThan(9);
        // Nothing sticks out at the sides, and what does not fit below can be scrolled to.
        expect(g.frame.width * g.scale, what).toBeLessThanOrEqual(across + 0.5);
        if (!g.scrolls) expect(g.frame.height * g.scale, what).toBeLessThanOrEqual(down + 0.5);
        g.names.forEach(([x, y], i) => g.names.slice(i + 1).forEach(([a, b]) => expect(Math.abs(x - a) > 60 || Math.abs(y - b) > 24, what).toBe(true)));
      }
    }
  });
  it('waits for its size without breaking', () => {
    expect(arrange(3, 0, 0).at).toHaveLength(3);
  });
});

it('names a few of many', () => {
  expect([few(['a']), few(['a', 'b', 'c', 'd']), few(['a', 'b', 'c', 'd', 'e'])]).toEqual(['a', 'a, b, c and d', 'a, b, c and 2 more']);
});
