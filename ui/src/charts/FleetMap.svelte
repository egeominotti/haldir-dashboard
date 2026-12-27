<script lang="ts">
  import { count, HOUR, span, spell } from '../lib/format';
  import { iso } from '../lib/iso';
  import { covers, threats, trailing } from '../lib/series';
  import { fleet, view } from '../lib/store.svelte';
  import type { Counts, NodeView, Series, Verdict } from '../lib/types';
  import Tower from './Tower.svelte';

  let { series, playing }: { series: Series | null; playing: boolean } = $props();
  const SIZE = 2.3;
  const STEP = 3.8;
  const perRow = $derived(fleet.nodes.length <= 4 ? 4 : Math.max(4, Math.ceil(fleet.nodes.length / Math.ceil(fleet.nodes.length / 6))));
  let [across, down] = $state([0, 0]);
  // On a narrow map the words are larger than the drawing, and need room before the next row.
  const apart = $derived(across && across < 700 ? 1.1 : 0);
  const place = (i: number): [number, number] => {
    const [col, row] = [i % perRow, Math.floor(i / perRow)];
    return [col * STEP + row * (5 + apart), -col * STEP + row * (1.2 + apart)];
  };
  const NOTHING: Counts = { trapped: 0, dropped: 0, seen: 0 };

  function reading(node: NodeView): { counts: Counts; known: boolean } {
    if (view.moment === null) return { counts: node.hour, known: node.link === 'live' };
    const s = series?.nodes[node.id];
    if (!s || !series || !s.covered) return { counts: NOTHING, known: false };
    return { counts: trailing(s, series, view.moment, HOUR), known: view.moment >= s.covered[0] && view.moment <= s.covered[1] + series.bucket_ms };
  }
  const items = $derived(fleet.nodes.map((node, i) => ({ node, at: place(i), ...reading(node) })));
  // While replaying, the tallest hour of the day sets the height, so towers can be compared over time.
  const peakOfDay = $derived.by(() => {
    if (!series) return 0;
    const width = Math.round(HOUR / series.bucket_ms);
    let best = 0;
    for (const n of Object.values(series.nodes)) {
      let run = 0;
      n.trapped.forEach((t, i) => {
        run += t + (n.dropped[i] ?? 0) + (n.seen[i] ?? 0) - (i >= width ? (n.trapped[i - width] ?? 0) + (n.dropped[i - width] ?? 0) + (n.seen[i - width] ?? 0) : 0);
        best = Math.max(best, run);
      });
    }
    return best;
  });
  const max = $derived(Math.max(10, view.moment === null ? Math.max(...items.map((i) => threats(i.counts))) : peakOfDay));
  const painted = $derived(items.toSorted((a, b) => a.at[0] + a.at[1] - b.at[0] - b.at[1]));
  const links = $derived(
    items.flatMap((a, i) => a.node.peers.flatMap((peer) => {
      const j = items.findIndex((b) => b.node.id === peer);
      const b = items[j];
      if (!b || (j < i && b.node.peers.includes(a.node.id))) return [];
      const [near, far] = i < j ? [a, b] : [b, a];
      const [p, q] = [iso(near.at[0] + SIZE, near.at[1]), iso(far.at[0], far.at[1] + SIZE)];
      return [{ key: `${near.node.id}-${far.node.id}`, d: `M${p[0]} ${p[1]}L${q[0]} ${q[1]}`, hot: [a.node.id, b.node.id].includes(view.node ?? '') }];
    })),
  );
  const frame = $derived.by(() => {
    const xs = items.flatMap(({ at: [x, y] }) => [iso(x, y + SIZE)[0], iso(x + SIZE, y)[0]]);
    const ys = items.flatMap(({ at: [x, y] }) => [iso(x, y)[1], iso(x + SIZE, y + SIZE)[1]]);
    const [left, right, top, bottom] = [Math.min(...xs) - 60, Math.max(...xs) + 60, Math.min(...ys) - 98, Math.max(...ys) + 58];
    return { left, top, width: right - left, height: bottom - top };
  });
  // The drawing shrinks on small screens; its words do not.
  const grow = $derived(Math.min(1.7, Math.max(1, 1 / (Math.min(across / frame.width, down / frame.height) || 1))));
  function words(i: (typeof items)[number]): string {
    const { node, counts } = i;
    if (view.moment === null && node.stopped) return 'Haldir is down';
    if (view.moment === null && node.link === 'connecting') return node.error ? 'not reached yet' : 'connecting';
    if (view.moment === null && node.link !== 'live') return node.last_seen ? `last seen ${span(fleet.now - node.last_seen)} ago` : 'not connected';
    if (!i.known) return 'no data';
    const stopped = counts.trapped + counts.dropped;
    const part = view.moment === null ? covers(node, fleet.now) : null;
    if (part !== null) return `${count(threats(counts))} in ${spell(part)}`;
    if (!counts.seen) return node.shadow ? '0 seen only' : `${count(stopped)} stopped`;
    return stopped ? `${count(stopped)} stopped, ${count(counts.seen)} seen` : `${count(counts.seen)} seen only`;
  }

  // Each falling block is one event that just happened.
  let drops = $state.raw<{ key: number; node: string; verdict: Verdict }[]>([]);
  $effect(() => fleet.onEvents((events) => {
    // Where the map is not shown nothing lands, so nothing would take them away.
    if (view.moment !== null || document.hidden || !across) return;
    // An event comes again when more is known about it.
    const next = new Map(drops.map((d) => [d.key, d]));
    for (const e of events) if (e.verdict !== 'allowed') next.set(e.id, { key: e.id, node: e.node, verdict: e.verdict });
    drops = [...next.values()].slice(-24);
  }));
</script>

{#if items.length}
  <svg bind:clientWidth={across} bind:clientHeight={down} viewBox="{frame.left} {frame.top} {frame.width} {frame.height}" role="group" aria-label="Fleet map">
    {#each links as l (l.key)}<path d={l.d} fill="none" stroke={l.hot ? 'var(--ink)' : 'var(--line2)'} stroke-width="1.4" />{/each}
    {#each painted as i (i.node.id)}
      <Tower node={i.node} counts={i.counts} known={i.known} x={i.at[0]} y={i.at[1]} size={SIZE} {max} note={words(i)} fast={playing}
        selected={!view.actor && view.node === i.node.id} drops={drops.filter((d) => d.node === i.node.id)} onselect={() => view.selectNode(i.node.id)}
        onlanded={(key) => (drops = drops.filter((d) => d.key !== key))} />
    {/each}
    <!-- Names go last, so no platform covers them. -->
    {#each items as i (i.node.id)}
      {const [x, y] = $derived(iso(i.at[0] + SIZE, i.at[1] + SIZE))}
      <text {x} y={y + 7 + 13 * grow} text-anchor="middle" style:font-size="{13 * grow}px" aria-hidden="true">{i.node.id}<tspan {x} dy={17 * grow} style:font-size="{12 * grow}px">{words(i)}</tspan></text>
    {/each}
  </svg>
{/if}

<style>
  svg { width: 100%; height: 100%; display: block; }
  text { font-family: JB, monospace; fill: var(--ink); paint-order: stroke; stroke: var(--bg); stroke-width: 5px; stroke-linejoin: round; pointer-events: none; }
  tspan { fill: var(--muted); }
</style>
