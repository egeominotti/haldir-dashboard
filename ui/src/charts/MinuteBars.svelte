<script lang="ts">
  import { untrack } from 'svelte';
  import { get } from '../lib/api';
  import { clock, HOUR } from '../lib/format';
  import { live } from '../lib/load.svelte';
  import { aligned, barsPath, isCovered } from '../lib/series';
  import { fleet } from '../lib/store.svelte';
  import type { Series } from '../lib/types';

  let { id }: { id: string } = $props();
  const H = 88;
  const data = live((signal) => {
    const [from, to] = aligned(untrack(() => fleet.now), HOUR, 60);
    return get<Series>('/api/series', { from, to, buckets: 60 }, signal);
  });
  const node = $derived(data.value?.nodes[id]);
  // An observing node only has "seen" and an enforcing one never does, except across a mode change.
  const low = $derived(node ? node.trapped.map((t, i) => t + (node.seen[i] ?? 0)) : []);
  const peak = $derived(Math.max(0, ...low.map((v, i) => v + (node?.dropped[i] ?? 0))));
  const scale = $derived((H - 2) / Math.max(4, peak));
  const unknown = $derived(data.value && node ? low.map((_, i) => (isCovered(node, data.value!, i) ? 0 : 1)) : []);
  let at = $state<number | null>(null);
  let width = $state(0);
  const words = $derived.by(() => {
    if (at === null || !node || !data.value) return null;
    const time = clock(data.value.from + at * data.value.bucket_ms, false);
    if (unknown[at]) return { time, text: 'no data' };
    const parts = ([['trapped', node.trapped[at]], ['dropped', node.dropped[at]], ['seen only', node.seen[at]]] as const).filter(([, n]) => n);
    return { time, text: parts.map(([w, n]) => `${n} ${w}`).join(', ') || 'nothing' };
  });
  const point = (e: PointerEvent) => {
    const box = (e.currentTarget as HTMLElement).getBoundingClientRect();
    at = Math.min(59, Math.max(0, Math.floor(((e.clientX - box.left) / box.width) * 60)));
  };
  function onkeydown(e: KeyboardEvent) {
    const step = e.key === 'ArrowLeft' ? -1 : e.key === 'ArrowRight' ? 1 : 0;
    if (!step) return;
    e.preventDefault();
    at = Math.min(59, Math.max(0, (at ?? 60) + step));
  }
</script>

<div class="chart" role="slider" tabindex="0" aria-label="Threats per minute on {id}, last hour" aria-valuemin="0" aria-valuemax="59" aria-valuenow={at ?? 59}
  aria-valuetext={words ? `${words.time}: ${words.text}` : `peak ${peak} per minute`} bind:clientWidth={width} onpointermove={point} onpointerleave={() => (at = null)} onblur={() => (at = null)} {onkeydown}>
  <svg viewBox="0 0 60 {H}" preserveAspectRatio="none" aria-hidden="true">
    <defs><pattern id="hatch-{id}" width=".6" height="6" patternUnits="userSpaceOnUse"><path d="M0 6L.6 0" stroke="var(--line2)" stroke-width="1" vector-effect="non-scaling-stroke" /></pattern></defs>
    <path d={barsPath(unknown, null, H, H, 0)} fill="url(#hatch-{id})" />
    {#if at !== null}<path d="M{at} 0h1v{H}h-1z" fill="var(--sel)" />{/if}
    {#if node}
      <path d={barsPath(node.seen, null, scale, H)} fill="var(--muted)" />
      <path d={barsPath(node.trapped, node.seen, scale, H)} fill="var(--warn)" />
      <path d={barsPath(node.dropped, low, scale, H)} fill="var(--crit)" />
    {/if}
    <path d="M0 {H - .5}H60" stroke="var(--line2)" vector-effect="non-scaling-stroke" />
  </svg>
  {#if words && at !== null}<div class="tip" style:left="{Math.min(Math.max(0, ((at + .5) / 60) * width - 70), Math.max(0, width - 170))}px">{words.time} <span>{words.text}</span></div>{/if}
</div>
<div class="axis"><span>1 hour ago</span><span>{data.error ?? `peak ${peak} per minute`}</span><span>now</span></div>

<style>
  .chart { position: relative; }
  svg { display: block; width: 100%; height: 88px; }
  .tip { top: -8px; }
  .axis { display: flex; justify-content: space-between; color: var(--dim); font-size: .75rem; margin-top: 4px; }
</style>
