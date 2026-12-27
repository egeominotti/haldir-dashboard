import type { ThreatEvent } from './types';

/** Adds events to a list, newest first. An event that is already there takes its new form. */
export function merge(rows: ThreatEvent[], news: ThreatEvent[]): ThreatEvent[] {
  const fresh = new Map(news.map((e) => [e.id, e]));
  const kept = rows.map((row) => {
    const now = fresh.get(row.id);
    fresh.delete(row.id);
    return now ?? row;
  });
  const added = [...fresh.values()].reverse();
  const late = added.some((e, i) => e.ts < ((added[i + 1] ?? kept[0])?.ts ?? 0));
  const all = added.concat(kept);
  return late ? all.sort((a, b) => b.ts - a.ts || b.id - a.id) : all;
}
