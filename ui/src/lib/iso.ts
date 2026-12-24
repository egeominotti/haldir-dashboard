/** Isometric projection, the same one Haldir's documentation uses. */
export type Point = [number, number];
const COS = Math.cos(Math.PI / 6);

export const iso = (x: number, y: number, z = 0, unit = 34): Point => [(x - y) * COS * unit, ((x + y) * 0.5 - z) * unit];
export const poly = (points: Point[]) => points.map(([x, y]) => `${x.toFixed(1)},${y.toFixed(1)}`).join(' ');

/** The three visible faces of a box standing at (x, y, z). */
export function box(x: number, y: number, w: number, d: number, h: number, z = 0, unit = 34) {
  const top = z + h;
  const p = (a: number, b: number, c: number) => iso(a, b, c, unit);
  return {
    top: poly([p(x, y, top), p(x + w, y, top), p(x + w, y + d, top), p(x, y + d, top)]),
    left: poly([p(x, y + d, top), p(x + w, y + d, top), p(x + w, y + d, z), p(x, y + d, z)]),
    right: poly([p(x + w, y, top), p(x + w, y + d, top), p(x + w, y + d, z), p(x + w, y, z)]),
  };
}
