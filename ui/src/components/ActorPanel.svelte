<script lang="ts">
  import GapStrip from '../charts/GapStrip.svelte';
  import { get } from '../lib/api';
  import { list, pause, plural, span, stamp } from '../lib/format';
  import { live } from '../lib/load.svelte';
  import { fleet, view } from '../lib/store.svelte';
  import type { Actor, ThreatEvent, Verdict } from '../lib/types';
  import { classWord, kindWord } from '../lib/words';
  import Mark from './Mark.svelte';

  let { id }: { id: string } = $props();
  const data = live((signal) => get<Actor>('/api/actors', { id }, signal));
  const actor = $derived(data.value?.actor === id ? data.value : null);

  /** Same action in a row on the same node: one step with a count. */
  type Step = { event: ThreatEvent; times: number };
  const steps = $derived.by(() => {
    const out: Step[] = [];
    for (const event of actor?.events ?? []) {
      const last = out.at(-1);
      if (last && last.event.kind === event.kind && last.event.node === event.node && last.event.verdict === event.verdict && last.event.path === event.path) last.times += 1;
      else out.push({ event, times: 1 });
    }
    return out;
  });
  const gaps = $derived.by(() => {
    const before: Record<string, number> = {};
    const out: [number, Verdict][] = [];
    for (const e of actor?.events.toReversed() ?? []) {
      const last = before[e.node];
      if (last !== undefined) out.push([e.ts - last, e.verdict]);
      before[e.node] = e.ts;
    }
    return out;
  });
  const active = $derived((actor?.bans ?? []).filter((b) => b.expires === null || b.expires > fleet.now));
  let all = $state(false);
</script>

<div class="sec">
  <h2>{id}</h2>
  {#if actor}
    <p>{actor.class === 'unknown' ? 'Not classified' : classWord(actor.class).replace(/^./, (c) => c.toUpperCase())}, seen on {list(actor.nodes)}.
      {plural(actor.count, 'event')} in {span(Math.max(1000, actor.last - actor.first))}{actor.canaries.length ? `, ${plural(actor.canaries.length, 'decoy')} tripped` : ''}.</p>
  {:else if data.error}<p class="bad">{data.error}</p>{:else}<p class="note">Loading</p>{/if}
</div>
{#if actor}
  <div class="sec">
    <h3>Bans</h3>
    {#if active.length}
      <dl>{#each active as b (b.node + b.kind)}<dt>{b.node}</dt><dd><Mark verdict={b.verdict} text="{b.verdict}, {b.expires ? `${span(b.expires - fleet.now)} left` : 'permanent'}" /></dd>{/each}</dl>
    {:else}<p class="note">Not banned on any connected node.</p>{/if}
  </div>
  {#if gaps.length}
    <div class="sec">
      <h3>Pauses between events</h3>
      <GapStrip {gaps} median={actor.median_gap_ms} height={44} axis />
      {#if actor.median_gap_ms !== null}<p class="note">Half of them are shorter than {pause(actor.median_gap_ms)}.</p>{/if}
    </div>
  {/if}
  <div class="sec">
    <h3>What it did</h3>
    <ol>
      {#each all ? steps : steps.slice(0, 30) as { event, times } (event.id)}
        <li class={{ on: event.id === view.event }}>
          <Mark verdict={event.verdict} word={false} />
          <div><b>{kindWord(event.kind)}{times > 1 ? `, ${times} times` : ''}</b>
            {#if event.path}<small>{event.path}</small>{/if}
            <small>{stamp(event.ts, fleet.now)} on {event.node}</small></div>
        </li>
      {/each}
    </ol>
    {#if steps.length > 30 && !all}<button class="btn" onclick={() => (all = true)}>Show {steps.length - 30} more</button>{/if}
  </div>
{/if}

<style>
  ol { list-style: none; padding: 0; }
  li { display: grid; grid-template-columns: 11px 1fr; gap: 0 14px; padding: 0 0 14px; position: relative; }
  li > :global(.mark) { align-self: start; margin-top: 4px; }
  li:not(:last-child)::before { content: ''; position: absolute; left: 5px; top: 18px; bottom: -3px; border-left: 1px solid var(--line2); }
  li b { font-weight: 400; display: block; }
  li.on b { font-weight: 600; }
  small { display: block; font-size: 12px; color: var(--muted); overflow-wrap: anywhere; }
</style>
