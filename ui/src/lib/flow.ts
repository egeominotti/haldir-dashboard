/** Layout of the flow chart: attack, node, outcome. Pure, so it can be tested. */
import type { FlowLink, Verdict } from './types';
import { kindWord, VERDICT_WORDS } from './words';

export interface Block { key: string; label: string; count: number; x: number; y: number; h: number }
export interface Ribbon {
  key: string; from: string; to: string; verdict: Verdict; count: number;
  x0: number; x1: number; y0: number; y1: number; h: number;
}
export interface FlowLayout { kinds: Block[]; nodes: Block[]; verdicts: Block[]; ribbons: Ribbon[]; total: number }

const ORDER: Verdict[] = ['trapped', 'dropped', 'seen'];
export const OTHER = 'Everything else';

export function layoutFlow(links: FlowLink[], width: number, height: number, { bar = 8, gap = 14, top = 8 } = {}): FlowLayout {
  const byKind = new Map<string, number>();
  for (const l of links) byKind.set(kindWord(l.kind), (byKind.get(kindWord(l.kind)) ?? 0) + l.count);
  const ranked = [...byKind].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
  // One leftover does not need a group.
  const named = new Set((ranked.length > top + 1 ? ranked.slice(0, top) : ranked).map(([k]) => k));

  // Kinds that read the same are one flow.
  const flows = new Map<string, { kind: string; node: string; verdict: Verdict; count: number }>();
  for (const l of links) {
    const kind = named.has(kindWord(l.kind)) ? kindWord(l.kind) : OTHER;
    const key = `${kind}|${l.node}|${l.verdict}`;
    const flow = flows.get(key);
    if (flow) flow.count += l.count;
    else flows.set(key, { kind, node: l.node, verdict: l.verdict, count: l.count });
  }
  const list = [...flows.values()];
  const total = list.reduce((sum, f) => sum + f.count, 0);
  const totals = (pick: (f: (typeof list)[number]) => string) => {
    const out = new Map<string, number>();
    for (const f of list) out.set(pick(f), (out.get(pick(f)) ?? 0) + f.count);
    return out;
  };
  const sorted = (m: Map<string, number>) => [...m].sort((a, b) => Number(a[0] === OTHER) - Number(b[0] === OTHER) || b[1] - a[1] || a[0].localeCompare(b[0]));
  const kindTotals = sorted(totals((f) => f.kind));
  const nodeTotals = sorted(totals((f) => f.node));
  const verdictTotals = [...totals((f) => f.verdict)].sort((a, b) => ORDER.indexOf(a[0] as Verdict) - ORDER.indexOf(b[0] as Verdict));

  const most = Math.max(kindTotals.length, nodeTotals.length, verdictTotals.length, 1);
  const scale = total ? Math.max(0, height - gap * (most - 1)) / total : 0;
  const column = (entries: [string, number][], x: number, label: (k: string) => string): Block[] => {
    const used = total * scale + gap * (entries.length - 1);
    let y = (height - used) / 2;
    return entries.map(([key, count]) => {
      const block = { key, label: label(key), count, x, y, h: count * scale };
      y += block.h + gap;
      return block;
    });
  };
  const same = (k: string) => k;
  const kinds = column(kindTotals, 0, same);
  const nodes = column(nodeTotals, (width - bar) / 2, same);
  const verdicts = column(verdictTotals, width - bar, (k) => VERDICT_WORDS[k as Verdict]);

  const rank = (blocks: Block[]) => new Map(blocks.map((b, i) => [b.key, i]));
  const [rk, rn, rv] = [rank(kinds), rank(nodes), rank(verdicts)];
  const at = (m: Map<string, number>, k: string) => m.get(k) ?? 0;
  const ribbons: Ribbon[] = [];
  /** Stacks ribbons at both ends in an order that keeps crossings low. */
  const connect = (left: Block[], right: Block[], rl: Map<string, number>, rr: Map<string, number>, items: { from: string; to: string; verdict: Verdict; count: number }[]) => {
    const start = new Map(left.map((b) => [b.key, b.y]));
    const end = new Map(right.map((b) => [b.key, b.y]));
    const made = items
      .sort((a, b) => at(rl, a.from) - at(rl, b.from) || at(rr, a.to) - at(rr, b.to) || at(rv, a.verdict) - at(rv, b.verdict))
      .map((f) => {
        const h = f.count * scale;
        const y0 = start.get(f.from) ?? 0;
        start.set(f.from, y0 + h);
        return { ...f, key: `${f.from}|${f.to}|${f.verdict}`, h, y0, y1: 0, x0: (left[0]?.x ?? 0) + bar, x1: right[0]?.x ?? 0 };
      });
    for (const r of [...made].sort((a, b) => at(rr, a.to) - at(rr, b.to) || at(rl, a.from) - at(rl, b.from) || at(rv, a.verdict) - at(rv, b.verdict))) {
      r.y1 = end.get(r.to) ?? 0;
      end.set(r.to, r.y1 + r.h);
    }
    ribbons.push(...made);
  };
  connect(kinds, nodes, rk, rn, list.map((f) => ({ from: f.kind, to: f.node, verdict: f.verdict, count: f.count })));
  const out = new Map<string, { from: string; to: string; verdict: Verdict; count: number }>();
  for (const f of list) {
    const key = `${f.node}|${f.verdict}`;
    const link = out.get(key);
    if (link) link.count += f.count;
    else out.set(key, { from: f.node, to: f.verdict, verdict: f.verdict, count: f.count });
  }
  connect(nodes, verdicts, rn, rv, [...out.values()]);
  return { kinds, nodes, verdicts, ribbons, total };
}

export function ribbonPath(r: Ribbon): string {
  const m = (r.x0 + r.x1) / 2;
  // Hair-thin flows stay visible.
  const h = Math.max(r.h, 0.75);
  return `M${r.x0} ${r.y0}C${m} ${r.y0} ${m} ${r.y1} ${r.x1} ${r.y1}V${r.y1 + h}C${m} ${r.y1 + h} ${m} ${r.y0 + h} ${r.x0} ${r.y0 + h}Z`;
}
/** Line through the middle of a ribbon, followed by arriving events. */
export function ribbonSpine(r: Ribbon): string {
  const m = (r.x0 + r.x1) / 2;
  return `M${r.x0} ${r.y0 + r.h / 2}C${m} ${r.y0 + r.h / 2} ${m} ${r.y1 + r.h / 2} ${r.x1} ${r.y1 + r.h / 2}`;
}
