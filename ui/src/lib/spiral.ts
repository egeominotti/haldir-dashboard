/** The trap drawn as a square spiral, like its mark. The way out is at 0, the centre at 1. */
import { MINUTE } from './format';
import type { Point } from './iso';

/** Corners from the exit inwards. `size` is the outer side, `lane` the corridor width. */
export function spiral(size: number, lane: number): Point[] {
  const out: Point[] = [[size, 0], [0, 0], [0, size], [size, size]];
  for (let k = 1; size - 2 * k * lane > lane * 0.5; k++) {
    const [low, high] = [k * lane, size - k * lane];
    out.push([high + lane, low], [low, low], [low, high], [high, high]);
  }
  return out;
}

export interface Track { corners: Point[]; lengths: number[]; total: number }
export function track(corners: Point[]): Track {
  const lengths = [0];
  corners.forEach(([x, y], i) => {
    const before = corners[i - 1];
    if (before) lengths.push(lengths[i - 1]! + Math.abs(x - before[0]) + Math.abs(y - before[1]));
  });
  return { corners, lengths, total: lengths.at(-1) ?? 0 };
}

export function placeOn(t: Track, fraction: number): Point {
  const far = Math.min(1, Math.max(0, fraction)) * t.total;
  const i = Math.max(1, t.lengths.findIndex((l) => l >= far));
  const [a, b] = [t.corners[i - 1]!, t.corners[i]!];
  const [from, to] = [t.lengths[i - 1]!, t.lengths[i]!];
  const k = to > from ? (far - from) / (to - from) : 0;
  return [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k];
}

const SCALES = [30, 60, 360, 1440, 10_080].map((m) => m * MINUTE);
/** Length of the spiral in time: enough for nine in ten, so one long ban does not squeeze the rest. */
export function spiralTime(left: number[]): number {
  const sorted = left.toSorted((a, b) => a - b);
  const most = sorted[Math.floor((sorted.length - 1) * 0.9)] ?? 0;
  return SCALES.find((s) => s >= most) ?? SCALES.at(-1)!;
}
