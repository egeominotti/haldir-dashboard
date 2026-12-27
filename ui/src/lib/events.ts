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

/** Newest first, `e` comes after `row`. */
export const isAfter = (e: ThreatEvent, row: ThreatEvent) => e.ts < row.ts || (e.ts === row.ts && e.id < row.id);

/**
 * What belongs in a list that goes on where `rows` end. A node tells of old threats too: those after
 * the last row are read when the reader gets there, or the ones in between would never be.
 */
export function within(rows: ThreatEvent[], news: ThreatEvent[], more: boolean): ThreatEvent[] {
  const last = rows.at(-1);
  return more && last ? news.filter((e) => !isAfter(e, last)) : news;
}
