import { HOUR, MINUTE } from './format';
import type { Counts, NodeSeries, NodeView, Series } from './types';

export const sum = (values: number[], from = 0, to = values.length) => {
  let total = 0;
  for (let i = Math.max(0, from); i < Math.min(values.length, to); i++) total += values[i] ?? 0;
  return total;
};
export const threats = (c: Counts) => c.trapped + c.dropped + c.seen;

/** Whether anything is known about a node during a bucket. */
export function isCovered(node: NodeSeries, series: Series, bucket: number): boolean {
  if (!node.covered) return false;
  const start = series.from + bucket * series.bucket_ms;
  return node.covered[1] > start && node.covered[0] < start + series.bucket_ms;
}

/** Threats of one node in the `width` milliseconds before `moment`. */
export function trailing(node: NodeSeries, series: Series, moment: number, width: number): Counts {
  const to = Math.ceil((moment - series.from) / series.bucket_ms);
  const from = to - Math.round(width / series.bucket_ms);
  return { trapped: sum(node.trapped, from, to), dropped: sum(node.dropped, from, to), seen: sum(node.seen, from, to) };
}

/** Window aligned to its buckets, so bars do not shiver as time passes. */
export function aligned(now: number, width: number, buckets: number): [number, number] {
  const bucket = Math.ceil(width / buckets);
  const to = Math.ceil(now / bucket) * bucket;
  return [to - bucket * buckets, to];
}

/** Bars as one path: hundreds of buckets cost one element. */
export function barsPath(values: number[], base: number[] | null, scale: number, height: number, gap = 0.25): string {
  let d = '';
  values.forEach((v, i) => {
    if (!v) return;
    const h = v * scale;
    const bottom = height - (base?.[i] ?? 0) * scale;
    d += `M${i + gap / 2} ${bottom}v${-h}h${1 - gap}v${h}z`;
  });
  return d;
}

/** Which numbers can be written over bars `room` pixels wide: those that end before the next one. */
export const readable = (counts: number[], room: number): boolean[] =>
  counts.map((n, i) => n > 0 && String(n).length * 7.3 <= (counts[i + 1] === 0 ? 2 : 1) * room);

/** How much of the last hour the counts of a node cover, when it is not all of it. */
export function covers(node: NodeView, now: number): number | null {
  if (node.history_from === null) return null;
  const known = now - node.history_from;
  // The hour starts to be whole a little before it is.
  return known < HOUR - 2 * MINUTE ? Math.max(MINUTE, Math.floor(known / MINUTE) * MINUTE) : null;
}

/** Nodes about which nothing is known between two moments, and those known only in part. */
export function blind(series: Series, from: number, to: number): { none: string[]; part: string[] } {
  const out = { none: [] as string[], part: [] as string[] };
  // A bucket of tolerance: the first one is rarely whole.
  const slack = series.bucket_ms;
  for (const [id, node] of Object.entries(series.nodes)) {
    if (!node.covered || node.covered[1] <= from || node.covered[0] >= to) out.none.push(id);
    else if (node.covered[0] > from + slack || node.covered[1] < to - slack) out.part.push(id);
  }
  return out;
}
