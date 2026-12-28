<script lang="ts">
  import Journey from '../charts/Journey.svelte';
  import Trap from '../charts/Trap.svelte';
  import { get } from '../lib/api';
  import { count, list, plural, span } from '../lib/format';
  import { live } from '../lib/load.svelte';
  import { Decoys } from '../lib/story';
  import { fleet, view } from '../lib/store.svelte';
  import type { Actor, Trapped, TrappedAgent } from '../lib/types';
  import { classWord, kindWord } from '../lib/words';

  const data = live((signal) => get<Trapped>('/api/trapped', {}, signal));
  let only = $state(false);
  let hot = $state<string | null>(null);
  let decoys = $state.raw<Decoys | null>(null);
  Decoys.load().then((d) => (decoys = d), () => {});

  /** `null` when it never gets out. */
  const until = (a: TrappedAgent) => a.places.reduce<number | null>((m, p) => (m === null || p.until === null ? null : Math.max(m, p.until)), 0);
  const inside = $derived((data.value?.agents ?? []).filter((a) => (until(a) ?? Infinity) > fleet.now));
  const agents = $derived(inside.filter((a) => a.class === 'ai_agent'));
  const shown = $derived(only ? agents : inside);
  /** The list holds the latest ones; the numbers are about all of them. */
  const out = $derived((data.value?.agents.length ?? 0) - inside.length);
  const total = $derived(Math.max(0, (data.value?.total ?? 0) - out));
  const ai = $derived(Math.max(agents.length, (data.value?.ai_agents ?? 0) - out));
  const next = $derived(inside.map((a) => until(a) ?? Infinity).reduce((a, b) => Math.min(a, b), data.value?.next && data.value.next > fleet.now ? data.value.next : Infinity));
  const cut = $derived((only ? ai : total) > shown.length);
  /** The one picked anywhere in the dashboard, or else the latest AI agent caught. */
  const chosen = $derived(view.actor ?? (agents[0] ?? inside[0])?.actor ?? null);
  const held = $derived(inside.find((a) => a.actor === chosen));
  const story = live(async (signal) => (chosen ? get<Actor>('/api/actors', { id: chosen }, signal) : null));
  const events = $derived(story.value?.actor === chosen ? story.value.events.toReversed() : []);
  const pages = $derived(fleet.nodes.reduce<number | null>((sum, n) => (n.maze_pages === null ? sum : (sum ?? 0) + n.maze_pages), null));
  const leaves = (a: TrappedAgent) => { const at = until(a); return at === null ? 'never' : span(at - fleet.now); };
</script>

<div class="trapped">
  <section>
    <div class="head">
      <h1>In the trap</h1>
      <div class="seg" role="group" aria-label="Who to show">
        <button aria-pressed={!only} onclick={() => (only = false)}>everyone</button><button aria-pressed={only} onclick={() => (only = true)}>AI agents</button>
      </div>
    </div>
    {#if data.error}<p class="bad">{data.error}</p>
    {:else if !data.value}<p class="note">Loading</p>
    {:else}
      <p>
        {#if inside.length}<b>{count(total)}</b> {total === 1 ? 'attacker is' : 'attackers are'} in the trap, <b>{count(ai)}</b> of them {ai === 1 ? 'an AI agent' : 'AI agents'}.
          {#if next !== Infinity}The next one gets out in {span(next - fleet.now)}.{/if}
        {:else if data.value.missing.length === fleet.nodes.length}Not known.{:else}The trap is empty.{/if}
        {#if data.value.missing.length}<span class="bad">{list(data.value.missing)} {data.value.missing.length === 1 ? 'is' : 'are'} not answering and not counted.</span>{/if}
      </p>
      {#if inside.length}
        <div class="both">
          <div class="scene"><Trap agents={shown} {chosen} bind:hot onchoose={(a) => view.selectActor(a)} /></div>
          <div class="people">
            <div class="row top" aria-hidden="true"><span>Address</span><span>Caught by</span><span class="num">Out in</span></div>
            <div class="rows">
              {#each shown as a (a.actor)}
                <button class={['row', { hot: hot === a.actor }]} aria-pressed={chosen === a.actor} onclick={() => view.selectActor(a.actor, a.caught)} onpointerenter={() => (hot = a.actor)} onpointerleave={() => (hot = null)}>
                  <span class="who">{a.actor}<small>{classWord(a.class)} on {a.places.map((p) => p.node).join(', ')}</small></span>
                  <span>{a.caught ? kindWord(a.caught.kind) : 'before this history'}<small>{a.caught ? `${span(fleet.now - a.caught.ts)} ago` : ''}</small></span>
                  <span class="num">{leaves(a)}</span>
                </button>
              {:else}<p class="note none">No AI agent is in the trap now.</p>{/each}
            </div>
          </div>
        </div>
        <p class="note key"><span><i class="agent"></i>AI agent</span><span><i></i>others</span><span>place on the spiral = time left</span>{#if cut}<span>the latest {count(shown.length)} are shown</span>{/if}</p>
      {/if}
    {/if}
  </section>
  {#if chosen}
    <section>
      <h2>What {chosen} did</h2>
      {#if story.error}<p class="bad">{story.error}</p>
      {:else if events.length}
        <p>{plural(events.length, 'recorded step')} across {plural(new Set(events.map((e) => e.layer)).size, 'kind')} of trap on {list(story.value?.nodes ?? [])}.
          {held ? `Still inside, out in ${leaves(held)}.` : story.value?.nodes.some((id) => data.value?.missing.includes(id)) ? 'Whether it is still inside is not known now.' : 'Not in the trap now.'}</p>
        {#key chosen}<Journey {events} {decoys} />{/key}
        <p class="note small">Haldir records what catches an attacker, not the maze pages it opens afterwards.
          {#if pages !== null}Those are only counted: {count(pages)} served across the fleet.{/if}</p>
      {:else}<p class="note">{story.value === null && !story.error ? 'Loading' : 'Its events are older than the history in memory.'}</p>{/if}
    </section>
  {/if}
</div>

<style>
  .trapped { overflow: auto; flex: 1; min-height: 0; }
  section { padding: 22px 24px; border-bottom: 1px solid var(--line); min-width: 0; }
  .head { display: flex; justify-content: space-between; align-items: center; gap: 12px; flex-wrap: wrap; }
  h1, h2 { font-size: 1.375rem; line-height: 1.2; overflow-wrap: anywhere; }
  .head + p { margin-top: 6px; }
  h2 + p { margin-top: 6px; }
  .both { display: grid; grid-template-columns: minmax(0, 1.25fr) minmax(330px, 1fr); gap: 20px; margin-top: 14px; height: 372px; }
  .scene { min-width: 0; min-height: 0; }
  .people { display: flex; flex-direction: column; min-height: 0; }
  .rows { overflow: auto; flex: 1; min-height: 0; }
  .row { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) 3.875rem; gap: 0 12px; width: 100%; padding: 6px 10px; border-bottom: 1px solid var(--line); }
  .row > span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .top { color: var(--muted); border-bottom-color: var(--line2); }
  .who { color: var(--ink); }
  small { display: block; font-size: .75rem; color: var(--muted); overflow: hidden; text-overflow: ellipsis; }
  .row.hot { background: var(--panel); }
  .row[aria-pressed='true'] { background: var(--sel); box-shadow: inset 2px 0 var(--ok); }
  .none { padding: 12px 10px; }
  .key { display: flex; gap: 4px 22px; flex-wrap: wrap; font-size: .75rem; margin-top: 10px; }
  .key i { display: inline-block; width: 10px; height: 10px; border: 1.4px solid var(--warn); margin-right: 7px; vertical-align: -1px; }
  .key i.agent { background: var(--warn); }
  .small { font-size: .75rem; margin-top: 14px; }
  @media (max-width: 1180px) { .both { grid-template-columns: minmax(0, 1fr); height: auto; } .scene { height: 300px; } .rows { max-height: 300px; } }
  @media (max-width: 900px) { section { padding: 18px 16px; } .scene { height: 230px; } }
</style>
