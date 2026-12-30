<script lang="ts">
  import GapStrip from '../charts/GapStrip.svelte';
  import { get } from '../lib/api';
  import { list, pause, plural, span, stamp } from '../lib/format';
  import { live } from '../lib/load.svelte';
  import { fleet, view } from '../lib/store.svelte';
  import { Decoys, steps } from '../lib/story';
  import type { Actor, Verdict } from '../lib/types';
  import { addressIn, banWord, classWord, clueWord, kindWord, ORDERED } from '../lib/words';
  import AddressPanel from './AddressPanel.svelte';
  import Mark from './Mark.svelte';

  let { id }: { id: string } = $props();
  const data = live((signal) => get<Actor>('/api/actors', { id }, signal));
  const actor = $derived(data.value?.actor === id ? data.value : null);

  const none = $derived(data.gone && addressIn(id) !== null);

  let decoys = $state.raw<Decoys | null>(null);
  Decoys.load().then((d) => (decoys = d), () => {});
  const story = $derived(steps(actor?.events ?? []));
  const gaps = $derived.by(() => {
    const before: Record<string, number> = {};
    const out: [number, Verdict][] = [];
    for (const e of actor?.events.filter((e) => e.count === 1).toReversed() ?? []) {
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
  {#if actor && !actor.events.length}<p>{addressIn(id) ? 'No events in memory for this address.' : 'No events in memory.'}</p>
  {:else if actor}
    <p>{actor.class === 'unknown' ? 'Not classified' : classWord(actor.class).replace(/^./, (c) => c.toUpperCase())}, seen on {list(actor.nodes)}.
      {plural(actor.count, 'event')} in {span(Math.max(1000, actor.last - actor.first))}{actor.canaries.length ? `, ${plural(actor.canaries.length, 'decoy')} tripped` : ''}.</p>
  {:else if data.error}<p class={{ bad: !none }}>{none ? 'No events in memory for this address.' : data.error}</p>{:else}<p class="note">Loading</p>{/if}
</div>
{#if addressIn(id)}<AddressPanel {id} />{/if}
{#if actor}
  {#if !addressIn(id)}<div class="sec">
    <h3>Bans</h3>
    {#if active.length}
      <dl>{#each active as b, i (i)}<dt>{b.node}</dt><dd><Mark verdict={b.verdict} text="{banWord(b)}, {b.expires ? `${span(b.expires - fleet.now)} left` : 'permanent'}" /></dd>{/each}</dl>
      {#if active.some((b) => b.verdict === 'seen')}<p class="note">{ORDERED}</p>{/if}
    {:else}<p class="note">Not banned on any connected node.</p>{/if}
  </div>{/if}
  {#if gaps.length}
    <div class="sec">
      <h3>Pauses between events</h3>
      <GapStrip {gaps} median={actor.median_gap_ms} height={44} axis />
      {#if actor.median_gap_ms !== null}<p class="note">Half of them are shorter than {pause(actor.median_gap_ms)}.</p>{/if}
    </div>
  {/if}
  {#if story.length}<div class="sec">
    <h3>What it did</h3>
    <ol>
      {#each all ? story : story.slice(0, 30) as { event, times } (event.id)}
        <li class={{ on: event.id === view.event }}>
          <Mark verdict={event.verdict} word={false} />
          <div><b>{kindWord(event.kind)}{times > 1 ? `, ${times} times` : ''}</b>
            {const where = $derived(decoys?.of(event) ?? event.path)}{#if where}<small>{event.method ? `${event.method} ` : ''}{where}</small>{/if}
            {#if event.clue && clueWord(event.clue)}<small>{clueWord(event.clue)}{event.verdict === 'seen' ? ', and it went out' : ''}</small>{/if}
            {#if event.kind === 'kernel_trip' && !event.clue}<small>This Haldir does not say which policy it was, or whether the program was stopped.</small>{/if}
            <small>{stamp(event.ts, fleet.now)} on {event.node}</small></div>
        </li>
      {/each}
    </ol>
    {#if story.length > 30 && !all}<button class="btn" onclick={() => (all = true)}>Show {story.length - 30} more</button>{/if}
  </div>{/if}
{/if}

<style>
  ol { list-style: none; padding: 0; }
  li { display: grid; grid-template-columns: 11px 1fr; gap: 0 14px; padding: 0 0 14px; position: relative; }
  li > :global(.mark) { align-self: start; margin-top: 4px; }
  li:not(:last-child)::before { content: ''; position: absolute; left: 5px; top: 18px; bottom: -3px; border-left: 1px solid var(--line2); }
  li b { font-weight: 400; display: block; }
  li.on b { font-weight: 600; }
  small { display: block; font-size: .75rem; color: var(--muted); overflow-wrap: anywhere; }
</style>
