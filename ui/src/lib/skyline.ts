/** Geometry of the skyline. `k` goes from 0 (flat grid) to 1 (standing towers); in between it folds. */
import type { Point } from './iso';

const TIME = (10 * Math.PI) / 180;
const DEPTH = (42 * Math.PI) / 180;
const ROW_FLAT = 30;
const ROW_DEEP = 34;
const AXIS = 30;
export const TOWER = 118;
const mix = (a: number, b: number, k: number) => a + (b - a) * k;

export interface Ground {
  height: number;
  /** Tallest possible tower, in pixels. */
  tower: number;
  /** Time in buckets and node in rows to pixels, `z` in pixels above the ground. */
  at: (t: number, n: number, z?: number) => Point;
  /** Pixels back to time and node on the ground. */
  under: (x: number, y: number) => Point;
}

/** `gutter` is the space for names, right of the last bucket, where no tower can cover them. */
export function ground(width: number, cols: number, rows: number, k: number, gutter: number): Ground {
  const depth = rows * ROW_DEEP * Math.cos(DEPTH);
  const flat = { ox: 2, oy: 6, ax: (width - gutter - 2) / cols, ay: 0, bx: 0, by: ROW_FLAT };
  const side = (width - gutter - depth - 2) / cols;
  const deep = { ox: depth + 2, oy: TOWER + 8, ax: side, ay: side * Math.tan(TIME), bx: -ROW_DEEP * Math.cos(DEPTH), by: ROW_DEEP * Math.sin(DEPTH) };
  const g = {
    ox: mix(flat.ox, deep.ox, k), oy: mix(flat.oy, deep.oy, k), ax: mix(flat.ax, deep.ax, k),
    ay: mix(flat.ay, deep.ay, k), bx: mix(flat.bx, deep.bx, k), by: mix(flat.by, deep.by, k),
  };
  const det = g.ax * g.by - g.bx * g.ay;
  return {
    height: g.oy + cols * g.ay + rows * g.by + AXIS,
    tower: TOWER * k,
    at: (t, n, z = 0) => [g.ox + t * g.ax + n * g.bx, g.oy + t * g.ay + n * g.by - z],
    under: (x, y) => {
      const [dx, dy] = [x - g.ox, y - g.oy];
      return [(dx * g.by - dy * g.bx) / det, (dy * g.ax - dx * g.ay) / det];
    },
  };
}

export function inside(points: Point[], x: number, y: number): boolean {
  let hit = false;
  points.forEach(([x1, y1], i) => {
    const [x2, y2] = points[(i + 1) % points.length]!;
    if (y1 > y !== y2 > y && x < ((x2 - x1) * (y - y1)) / (y2 - y1) + x1) hit = !hit;
  });
  return hit;
}

/** Outline of a tower standing on a cell: ground corners in front, raised corners behind. */
export function outline(g: Ground, t: number, n: number, z: number, inset: number): Point[] {
  const [t0, t1, n0, n1] = [t + inset, t + 1 - inset, n + inset, n + 1 - inset];
  return [g.at(t0, n0, z), g.at(t1, n0, z), g.at(t1, n0), g.at(t1, n1), g.at(t0, n1), g.at(t0, n1, z)];
}
