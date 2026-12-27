/** What an attacker did, told from its events. */
import { get } from './api';
import { MINUTE } from './format';
import { gapPosition } from './gaps';
import type { Answer, Canary, ThreatEvent } from './types';

export interface Step { event: ThreatEvent; times: number }
/** Same action in a row on the same node: one step with a count. */
export function steps(events: ThreatEvent[]): Step[] {
  const out: Step[] = [];
  for (const event of events) {
    const last = out.at(-1);
    if (last && last.event.kind === event.kind && last.event.node === event.node && last.event.verdict === event.verdict && last.event.path === event.path) last.times += event.count;
    else out.push({ event, times: event.count });
  }
  return out;
}

/** Horizontal distance after a pause: a burst stays tight, a break opens up. */
export const stride = (pause: number) => 9 + 46 * gapPosition(pause) ** 1.4;

/** The latest events that fit in `width`, oldest first, with their positions. */
export function walk(events: ThreatEvent[], width: number): { event: ThreatEvent; x: number; pause: number }[] {
  const out: { event: ThreatEvent; x: number; pause: number }[] = [];
  let used = 0;
  for (let i = events.length - 1; i >= 0; i--) {
    const [event, next] = [events[i]!, events[i + 1]];
    if (next) used += stride(next.ts - event.ts);
    if (used > width) break;
    out.push({ event, x: used, pause: i ? event.ts - events[i - 1]!.ts : 0 });
  }
  return out.reverse().map((s) => ({ ...s, x: used > width ? width - s.x : (out.at(0)?.x ?? 0) - s.x }));
}

/** Haldir logs which decoy was touched by its identifier; its list of canaries says where that decoy is. */
export class Decoys {
  #where = new Map<string, string>();
  static #last: { at: number; made: Promise<Decoys> } | null = null;
  /** Asking runs a command on every node, so an answer is kept for five minutes. */
  static load(): Promise<Decoys> {
    if (!Decoys.#last || Date.now() - Decoys.#last.at > 5 * MINUTE) {
      const made = Decoys.#read();
      Decoys.#last = { at: Date.now(), made };
      made.catch(() => (Decoys.#last = null));
    }
    return Decoys.#last.made;
  }
  static async #read(): Promise<Decoys> {
    const made = new Decoys();
    for (const answer of await get<Answer<Canary[]>[]>('/api/canaries')) {
      for (const c of answer.data ?? []) made.#where.set(`${answer.node}|${c.id_hex}`, /\((.+)\)$/.exec(c.source)?.[1] ?? c.source);
    }
    return made;
  }
  /** Path, detail or decoy behind an event. */
  of(e: ThreatEvent): string | null {
    return e.path ?? (e.canary ? (this.#where.get(`${e.node}|${e.canary}`) ?? null) : null);
  }
}
