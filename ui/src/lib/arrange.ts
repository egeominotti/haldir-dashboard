/** Where each node stands on the fleet map, for any number of them. */
import { iso, type Point } from './iso';

export const SIZE = 2.3;
const STEP = 3.8;
/** Drawn smaller than this, names cannot be read: the map scrolls instead. */
const LEAST = 0.5;

export interface Ground {
  at: Point[];
  frame: { left: number; top: number; width: number; height: number };
  /** Size on screen of one unit of the drawing. */
  scale: number;
  /** Too many for the room there is. */
  scrolls: boolean;
}

function frameOf(at: Point[]) {
  const xs = at.flatMap(([x, y]) => [iso(x, y + SIZE)[0], iso(x + SIZE, y)[0]]);
  const ys = at.flatMap(([x, y]) => [iso(x, y)[1], iso(x + SIZE, y + SIZE)[1]]);
  const [left, right, top, bottom] = [Math.min(...xs) - 60, Math.max(...xs) + 60, Math.min(...ys) - 98, Math.max(...ys) + 58];
  return { left, top, width: right - left, height: bottom - top };
}

export function arrange(count: number, across: number, down: number): Ground {
  // On a narrow map the words are larger than the drawing, and need room before the next row.
  const apart = across && across < 700 ? 1.1 : 0;
  const ground = (perRow: number, row: (n: number) => Point): Ground => {
    const at = Array.from({ length: count }, (_, i): Point => {
      const [col, [x, y]] = [i % perRow, row(Math.floor(i / perRow))];
      return [col * STEP + x, -col * STEP + y];
    });
    const frame = frameOf(at);
    return { at, frame, scale: Math.min(across / frame.width, down / frame.height), scrolls: false };
  };
  const perRow = count <= 4 ? 4 : Math.max(4, Math.ceil(count / Math.ceil(count / 6)));
  const few = ground(perRow, (n) => [n * (5 + apart), n * (1.2 + apart)]);
  if (!across || !down || few.scale >= LEAST) return few;
  // Rows straight below each other, every other one half a step aside, with room for the names.
  const many = (perRow: number) => ground(perRow, (n) => [n * 4.4 + (n % 2) * STEP / 2, n * 4.4 - (n % 2) * STEP / 2]);
  let best = many(1);
  let widest = best;
  for (let n = 2; n <= Math.min(count, 60); n++) {
    const next = many(n);
    if (next.scale > best.scale) best = next;
    if (next.frame.width * LEAST <= across) widest = next;
  }
  return best.scale >= LEAST ? best : { ...widest, scale: LEAST, scrolls: true };
}
