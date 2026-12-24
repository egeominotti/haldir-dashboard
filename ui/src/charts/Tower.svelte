<script lang="ts">
  import { cubicOut } from 'svelte/easing';
  import { Tween } from 'svelte/motion';
  import { box, iso } from '../lib/iso';
  import { calm } from '../lib/theme.svelte';
  import type { Counts, NodeView, Verdict } from '../lib/types';

  type Drop = { key: number; verdict: Verdict };
  let { node, counts, known, x, y, size, max, grow, note, selected, fast, drops, onselect, onlanded }: {
    node: NodeView; counts: Counts; known: boolean; x: number; y: number; size: number; max: number; grow: number; note: string;
    selected: boolean; fast: boolean; drops: Drop[]; onselect: () => void; onlanded: (key: number) => void;
  } = $props();
  const TALL = 2.7;
  const BASE = 0.32;
  const INSET = 0.62;
  const options = { easing: cubicOut };
  const low = new Tween(0, options);
  const high = new Tween(0, options);
  const observing = $derived(node.shadow === true);
  $effect(() => {
    const settle = { duration: calm() ? 0 : fast ? 90 : 420 };
    void low.set(((counts.trapped + counts.seen) / max) * TALL, settle);
    void high.set((counts.dropped / max) * TALL, settle);
  });
  const w = $derived(size - 2 * INSET);
  const plate = $derived(box(x, y, size, size, BASE));
  const lower = $derived(box(x + INSET, y + INSET, w, w, low.current, BASE));
  const upper = $derived(box(x + INSET, y + INSET, w, w, high.current, BASE + low.current + 0.05));
  const label = $derived(iso(x + size, y + size));
  const head = $derived(iso(x + size / 2, y + size / 2, BASE + low.current + high.current + 0.05));
  const small = box(-0.16, -0.16, 0.32, 0.32, 0.18);
</script>

{#snippet faces(b: ReturnType<typeof box>, stroke: string, top: string, dashed: boolean, extra = '')}
  <g {stroke} stroke-dasharray={dashed ? '5 4' : undefined} class="faces">
    <polygon fill="var(--panel)" points={b.left} /><polygon fill="var(--bg)" points={b.right} />
    <polygon fill="var(--bg)" points={b.top} /><polygon class={extra} fill={top} points={b.top} />
  </g>
{/snippet}

<g class="node" role="button" tabindex="0" aria-pressed={selected} aria-label="{node.id}, {observing ? 'observing' : 'enforcing'}, {note}" onclick={onselect}
  onkeydown={(e) => (e.key === 'Enter' || e.key === ' ') && (e.preventDefault(), onselect())}>
  {@render faces(plate, selected ? 'var(--ok)' : known ? 'var(--ink)' : 'var(--dim)', 'transparent', observing, 'plate')}
  {#if low.current > 0.004}{@render faces(lower, !known ? 'var(--dim)' : observing ? 'var(--muted)' : 'var(--warn)', known && !observing ? 'var(--warnf)' : 'transparent', observing)}{/if}
  {#if high.current > 0.004}{@render faces(upper, known ? 'var(--crit)' : 'var(--dim)', known ? 'var(--critf)' : 'transparent', false)}{/if}
  {#each drops as d (d.key)}
    <g transform="translate({head[0].toFixed(1)} {head[1].toFixed(1)})">
      <g class="drop {d.verdict}" onanimationend={() => onlanded(d.key)}><polygon points={small.left} /><polygon points={small.right} /><polygon points={small.top} /></g>
    </g>
  {/each}
  <text x={label[0]} y={label[1] + 7 + 13 * grow} text-anchor="middle" style:font-size="{13 * grow}px">{node.id}<tspan class="sub" x={label[0]} dy={17 * grow} style:font-size="{12 * grow}px">{note}</tspan></text>
</g>

<style>
  .node { cursor: pointer; outline: none; }
  .faces { stroke-width: 1.4; stroke-linejoin: round; }
  text { font-family: JB, monospace; fill: var(--ink); }
  .sub { fill: var(--muted); }
  .node:hover :global(.plate), .node:focus-visible :global(.plate) { fill: var(--panel2); }
  .node[aria-pressed='true'] :global(.plate) { fill: var(--sel); }
  .drop { stroke: var(--bg); stroke-width: .8; fill: var(--ink); animation: fall 620ms cubic-bezier(.5, 0, .9, .6) forwards; }
  .drop.trapped { fill: var(--warn); }
  .drop.dropped { fill: var(--crit); }
  @keyframes fall { from { transform: translateY(-96px); opacity: 0; } 25% { opacity: 1; } to { transform: none; opacity: 1; } }
  @media (prefers-reduced-motion: reduce) { .drop { animation-duration: 1ms; } }
</style>
