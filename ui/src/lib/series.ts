import type { Counts, NodeSeries, Series } from './types';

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
