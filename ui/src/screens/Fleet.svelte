<script lang="ts">
  import { untrack } from 'svelte';
  import FleetMap from '../charts/FleetMap.svelte';
  import Replay from '../charts/Replay.svelte';
  import Mark from '../components/Mark.svelte';
  import Stream from '../components/Stream.svelte';
  import { get } from '../lib/api';
  import { clock, count, HOUR } from '../lib/format';
  import { live } from '../lib/load.svelte';
  import { aligned, threats, trailing } from '../lib/series';
  import { fleet, HISTORY, view } from '../lib/store.svelte';
  import type { NodeView, Series } from '../lib/types';

  const FIVE_MINUTES = 288;
  const data = live((signal) => {
    const [from, to] = aligned(untrack(() => fleet.now), HISTORY, FIVE_MINUTES);
    return get<Series>('/api/series', { from, to, buckets: FIVE_MINUTES }, signal);
  }, 5000);
  let playing = $state(false);
  $effect(() => () => (view.moment = null));

  const counts = $derived(fleet.nodes.map((node) => {
    const past = data.value?.nodes[node.id];
    return { node, ...(view.moment !== null && data.value && past ? trailing(past, data.value, view.moment, HOUR) : node.hour) };
  }));
  const total = $derived(counts.reduce((a, b) => ({ trapped: a.trapped + b.trapped, dropped: a.dropped + b.dropped, seen: a.seen + b.seen }), { trapped: 0, dropped: 0, seen: 0 }));
  /** Nodes that account for most of what was stopped, when few of them do. */
  const mostly = $derived.by(() => {
    const stopped = total.trapped + total.dropped;
    if (stopped < 5) return [];
    const ranked = counts.toSorted((a, b) => b.trapped + b.dropped - a.trapped - a.dropped);
    for (const n of [1, 2]) {
      const top = ranked.slice(0, n);
      if (ranked.length > n + 1 && top.reduce((s, c) => s + c.trapped + c.dropped, 0) >= stopped * 0.7) return top.map((c) => c.node.id);
    }
    return [];
  });
  const away = $derived(fleet.silent.map((n) => n.id));
  const mode = (n: NodeView) => (n.link === 'connecting' ? 'connecting' : n.link !== 'live' ? 'no answer' : n.shadow ? 'observing' : 'enforcing');
</script>

{#snippet names(ids: string[])}{#each ids as id, i (id)}{i ? (i === ids.length - 1 ? ' and ' : ', ') : ''}<button class="word" onclick={() => view.selectNode(id)}>{id}</button>{/each}{/snippet}

<div class="fleet">
  <p class="lead">
    {view.moment === null ? 'In the last hour' : `In the hour before ${clock(view.moment, false)},`}
    {#if threats(total) === 0}nothing suspicious reached the fleet.
    {:else}
      <b>{count(total.trapped)}</b> {total.trapped === 1 ? 'request was' : 'requests were'} trapped and <b>{count(total.dropped)}</b> dropped{#if mostly.length}, mostly on {@render names(mostly)}{/if}.
      {#if total.seen}Observing nodes saw <b>{count(total.seen)}</b> more and let them through.{/if}
    {/if}
    {#if away.length && view.moment === null}{@render names(away)} {away.length === 1 ? 'is not answering, so its' : 'are not answering, so their'} latest numbers are missing.{/if}
  </p>
  <div class="list">
    {#each counts as c (c.node.id)}
      <button onclick={() => view.selectNode(c.node.id)}><span class="id">{c.node.id}</span><span class={['note', { bad: c.node.link !== 'live' }]}>{mode(c.node)}</span><span>{count(threats(c))}</span></button>
    {/each}
  </div>
  <div class="scene"><FleetMap series={data.value} {playing} /></div>
  <div class="key">
    <Mark verdict="trapped" /><Mark verdict="dropped" /><Mark verdict="seen" />
    <span><i></i>enforcing</span><span><i class="dashed"></i>observing</span><span>height = threats in one hour</span>
  </div>
  <Replay series={data.value} bind:playing />
  <Stream />
</div>

<style>
  .fleet { display: flex; flex-direction: column; min-height: 0; flex: 1; }
  .lead { padding: 18px 24px 0; font-size: 15px; line-height: 1.65; max-width: 96ch; }
  .scene { flex: 0 1 44%; min-height: 230px; padding: 0 12px; }
  .key { display: flex; gap: 4px 22px; padding: 0 24px 12px; color: var(--muted); font-size: 12px; flex-wrap: wrap; }
  .key i { display: inline-block; width: 20px; border-top: 1.5px solid var(--muted); vertical-align: middle; margin-right: 7px; }
  .key i.dashed { border-top-style: dashed; }
  .list { display: none; }
  @media (max-width: 900px) {
    .fleet { overflow: auto; display: block; }
    .fleet > :global(.stream) { height: 72vh; }
    .scene, .key { display: none; }
    .lead { padding: 16px; }
    .list { display: block; }
    .list button { display: grid; grid-template-columns: 1fr auto 60px; gap: 14px; width: 100%; padding: 10px 16px; border-top: 1px solid var(--line); }
    .list button > :last-child { text-align: right; }
    .id { color: var(--ink); }
  }
</style>
