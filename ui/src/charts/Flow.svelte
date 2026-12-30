<script lang="ts">
  /** Which attacks reached which node and how they ended. Arriving events travel along the ribbons. */
  import { untrack } from 'svelte';
  import ChartPanel from '../components/ChartPanel.svelte';
  import Mark from '../components/Mark.svelte';
  import { get } from '../lib/api';
  import { layoutFlow, OTHER, ribbonPath, type Block, type Ribbon } from '../lib/flow';
  import { count } from '../lib/format';
  import { live } from '../lib/load.svelte';
  import { fleet, view, window_ } from '../lib/store.svelte';
  import { calm } from '../lib/theme.svelte';
  import type { FlowLink, ThreatEvent, Verdict } from '../lib/types';
  import { kindWord } from '../lib/words';

  let shown = $state<'flow' | 'table'>('flow');
  let width = $state(0);
  let hot = $state<string | null>(null);
  let limit = $state(100);
  const data = live((signal) => {
    void view.range;
    const [from, to] = window_(untrack(() => fleet.now) + 1000);
    return get<FlowLink[]>('/api/flow', { from, to }, signal);
  });
  /** Room for the name of every node. */
  const H = $derived(Math.max(380, new Set(data.value?.map((l) => l.node)).size * 20));
  const narrow = $derived(width < 640);
  // Names decide the margins: 7.9 pixels a letter, plus the number beside them.
  const longest = $derived(Math.max(8, ...layoutFlow(data.value ?? [], 100, H).kinds.map((k) => k.label.length + String(k.count).length)));
  const left = $derived(narrow ? 128 : longest * 7.9 + 34);
  const right = $derived(narrow ? 90 : 148);
  const flow = $derived(layoutFlow(data.value ?? [], Math.max(120, width - left - right), H));
  const COLOUR: Record<Verdict, string> = { allowed: 'var(--ok)', seen: 'var(--muted)', trapped: 'var(--warn)', dropped: 'var(--crit)' };
  const finding = $derived.by(() => {
    if (!data.value) return 'Loading';
    const [kind, node] = [flow.kinds[0], flow.nodes[0]];
    if (!kind || !node) return 'No events are known for this window.';
    const share = (b: Block) => `${Math.round((b.count / flow.total) * 100)}%`;
    return `Most common: ${kind.label} (${share(kind)}). ${node.label} received ${share(node)} of everything.`;
  });
  const lit = (r: Ribbon) => hot === null || r.from === hot || r.to === hot || r.verdict === hot;

  type Mover = { id: number; path: Ribbon[]; verdict: Verdict; started: number };
  let movers: Mover[] = [];
  let dots = $state.raw<{ id: number; x: number; y: number; verdict: Verdict }[]>([]);
  let frame = 0;
  const along = (r: Ribbon, t: number): [number, number] => {
    const u = 1 - t;
    const m = (r.x0 + r.x1) / 2;
    const [a, b] = [r.y0 + r.h / 2, r.y1 + r.h / 2];
    return [u ** 3 * r.x0 + 3 * u * u * t * m + 3 * u * t * t * m + t ** 3 * r.x1, (u ** 3 + 3 * u * u * t) * a + (3 * u * t * t + t ** 3) * b];
  };
  function step(now: number) {
    movers = movers.filter((m) => now - m.started < 1800);
    dots = movers.map((m) => {
      const t = Math.min(1.9999, Math.max(0, (now - m.started) / 900));
      const [x, y] = along(m.path[Math.floor(t)]!, t % 1);
      return { id: m.id, x, y, verdict: m.verdict };
    });
    frame = movers.length ? requestAnimationFrame(step) : 0;
  }
  function arrive(events: ThreatEvent[]) {
    if (view.range || document.hidden || calm()) return;
    for (const e of events.slice(-12)) {
      const kind = flow.kinds.some((k) => k.key === kindWord(e.kind)) ? kindWord(e.kind) : OTHER;
      const first = flow.ribbons.find((r) => r.key === `${kind}|${e.node}|${e.verdict}`);
      const second = flow.ribbons.find((r) => r.key === `${e.node}|${e.verdict}|${e.verdict}`);
      if (first && second && movers.length < 48) movers.push({ id: e.id, path: [first, second], verdict: e.verdict, started: performance.now() });
    }
    if (movers.length && !frame) frame = requestAnimationFrame(step);
  }
  $effect(() => {
    const stop = fleet.onEvents(arrive);
    return () => (stop(), cancelAnimationFrame(frame));
  });
</script>

{#snippet blocks(items: Block[], side: 'left' | 'middle' | 'right')}
  {#each items as b (b.key)}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <g onpointerenter={() => (hot = b.key)} onpointerleave={() => (hot = null)}>
      <rect x={side === 'left' ? -left : b.x - 40} y={b.y - 5} width={side === 'middle' ? 130 : left} height={Math.max(b.h, 8) + 10} fill="transparent" />
      <rect x={b.x} y={b.y} width="8" height={Math.max(b.h, 1)} fill={side === 'right' ? COLOUR[b.key as Verdict] : 'var(--ink)'} />
      <text class={{ quiet: hot !== null && hot !== b.key }} x={side === 'left' ? -12 : b.x + 18} y={b.y + b.h / 2} text-anchor={side === 'left' ? 'end' : 'start'} dominant-baseline="central">
        {narrow && b.label.length > 15 ? `${b.label.slice(0, 14)}…` : b.label}{#if !narrow}<tspan class="n" dx="8">{count(b.count)}</tspan>{/if}
      </text>
    </g>
  {/each}
{/snippet}

<ChartPanel title="Flow" {finding} error={data.error} views={[['flow', 'flow'], ['table', 'table']]} bind:shown>
  {#if shown === 'table'}
    <div class="scroll"><table>
      <thead><tr><th>Attack</th><th>Node</th><th>Outcome</th><th class="num">Events</th></tr></thead>
      <tbody>{#each (data.value ?? []).slice(0, limit) as l (`${l.kind}|${l.layer}|${l.node}|${l.verdict}`)}
        <tr><td>{kindWord(l.kind)}</td><td>{l.node}</td><td><Mark verdict={l.verdict} /></td><td class="num">{count(l.count)}</td></tr>{/each}</tbody>
    </table></div>
    {#if (data.value?.length ?? 0) > limit}<button class="btn more" onclick={() => (limit += 500)}>Show {Math.min(500, (data.value?.length ?? 0) - limit)} more</button>{/if}
  {:else}
    <div bind:clientWidth={width}>
      {#if width}
        <svg {width} height={H + 12} viewBox="{-left} -6 {width} {H + 12}" role="img" aria-label="Flow from attack to node to outcome. {finding} The table view has every number.">
          {#each flow.ribbons as r (r.key)}<path d={ribbonPath(r)} fill={COLOUR[r.verdict]} class={['ribbon', { off: !lit(r), on: hot !== null && lit(r) }]} />{/each}
          {#each dots as d (d.id)}<rect x={d.x - 3} y={d.y - 3} width="6" height="6" fill={COLOUR[d.verdict]} stroke="var(--bg)" />{/each}
          {@render blocks(flow.kinds, 'left')}{@render blocks(flow.nodes, 'middle')}{@render blocks(flow.verdicts, 'right')}
        </svg>
      {/if}
    </div>
  {/if}
</ChartPanel>

<style>
  svg { display: block; }
  .more { margin-top: 14px; }
  .ribbon { opacity: .3; transition: opacity 140ms; pointer-events: none; }
  .ribbon.on { opacity: .62; }
  .ribbon.off { opacity: .07; }
  text { fill: var(--ink); font: 13px JB, monospace; paint-order: stroke; stroke: var(--bg); stroke-width: 4px; stroke-linejoin: round; }
  .n { fill: var(--muted); }
  .quiet { opacity: .5; }
</style>
