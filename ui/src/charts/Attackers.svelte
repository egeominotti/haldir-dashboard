<script lang="ts">
  /** One row per attacker: how far it got, and the pauses that tell a scanner from an AI agent. */
  import { untrack } from 'svelte';
  import ChartPanel from '../components/ChartPanel.svelte';
  import { get } from '../lib/api';
  import { count, pause, plural } from '../lib/format';
  import { AI_PAUSE_MIN, GAP_TICKS, gapPosition, SCANNER_MAX } from '../lib/gaps';
  import { live } from '../lib/load.svelte';
  import { fleet, view, window_ } from '../lib/store.svelte';
  import type { Attackers } from '../lib/types';
  import { classWord } from '../lib/words';
  import GapStrip from './GapStrip.svelte';

  type Sort = 'events' | 'nodes' | 'recent';
  let sort = $state<Sort>('events');
  let limit = $state(20);
  const data = live((signal) => {
    void view.range;
    const [from, to] = window_(untrack(() => fleet.now) + 1000);
    return get<Attackers>('/api/attackers', { from, to, sort, limit }, signal);
  });
  const rows = $derived(data.value?.attackers ?? []);
  const nodes = $derived(fleet.nodes.map((n) => n.id));
  let [across, screen] = $state([0, 0]);
  /** A column for every node, where they fit beside the rest of the row. */
  const wide = $derived(nodes.length <= 14 && (screen > 1180 ? 496 + nodes.length * 24 : 344 + nodes.length * 20) <= across);
  const most = $derived(Math.max(1, ...rows.flatMap((r) => Object.values(r.nodes))));
  const dot = (n: number) => 4 + 12 * Math.sqrt(n / most);
  const place = (ms: number) => `calc(6px + (100% - 12px) * ${gapPosition(ms)})`;
  const finding = $derived.by(() => {
    if (!data.value) return 'Loading';
    if (!rows.length) return 'No attacker in the events known for this window.';
    const far = rows.toSorted((a, b) => Object.keys(b.nodes).length - Object.keys(a.nodes).length)[0]!;
    const reach = Object.keys(far.nodes).length;
    return `${plural(data.value.total, 'attacker')}.${reach > 1 ? ` ${far.actor} reached ${reach} nodes.` : ''} Each mark is the pause before an event: scanners stay left of the first dashed line, AI agents work in bursts with breaks past the second.`;
  });
</script>

<svelte:window bind:innerWidth={screen} />
<ChartPanel title="Attackers" {finding} error={data.error} views={[['events', 'busiest'], ['nodes', 'most nodes'], ['recent', 'latest']]} bind:shown={sort}>
  {#if rows.length}
    <div class={['grid', { wide }]} style:--nodes={nodes.length} bind:clientWidth={across}>
      <div class="row head" aria-hidden="true">
        <span>Address</span><span class="class">Looks like</span>
        <span class="nodes">{#if wide}{#each nodes as n (n)}<i>{n}</i>{/each}{:else}Nodes{/if}</span>
        <span class="axis">
          <em style:left={place(SCANNER_MAX)}>scanner</em><em class="after" style:left={place(AI_PAUSE_MIN)}>AI agent pause</em>
          {#each GAP_TICKS as [ms, name] (ms)}<small style:left={place(ms)}>{name}</small>{/each}
        </span>
        <span class="num">Events</span>
      </div>
      {#each rows as r (r.actor)}
        <button class="row" aria-pressed={view.actor === r.actor} onclick={() => view.selectActor(r.actor)}
          aria-label="{r.actor}, {classWord(r.class)}, {plural(r.count, 'event')} on {Object.keys(r.nodes).join(', ')}{r.median_gap_ms === null ? '' : `, typical pause ${pause(r.median_gap_ms)}`}">
          <span class="who">{r.actor}</span><span class="class">{classWord(r.class)}</span>
          <span class="nodes">
            {#if wide}{#each nodes as n (n)}{const hits = $derived(r.nodes[n] ?? 0)}<i title={hits ? `${n}: ${count(hits)}` : undefined}>{#if hits}<u class={{ observing: fleet.node(n)?.shadow }} style:width="{dot(hits)}px" style:height="{dot(hits)}px"></u>{/if}</i>{/each}
            {:else}{Object.keys(r.nodes).length} of {nodes.length}{/if}
          </span>
          <span class="strip"><GapStrip gaps={r.gaps} median={r.median_gap_ms} /></span>
          <span class="num">{count(r.count)}</span>
        </button>
      {/each}
    </div>
    {#if (data.value?.total ?? 0) > rows.length && limit < 60}<button class="btn more" onclick={() => (limit = 60)}>Show more</button>{/if}
  {/if}
</ChartPanel>

<style>
  .row { display: grid; grid-template-columns: 158px 104px 70px minmax(120px, 1fr) 58px; gap: 0 14px; align-items: center; width: 100%; border-bottom: 1px solid var(--line); min-height: 34px; }
  .wide .row { grid-template-columns: 158px 104px calc(var(--nodes) * 24px) minmax(120px, 1fr) 58px; }
  button.row:hover { background: var(--panel); }
  button.row[aria-pressed='true'] { background: var(--sel); box-shadow: inset 2px 0 var(--ok); }
  .head { color: var(--muted); align-items: end; padding-bottom: 6px; border-bottom-color: var(--line2); }
  .who { color: var(--ink); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; padding-left: 8px; }
  .head > :first-child { padding-left: 8px; }
  .nodes { display: flex; }
  .nodes i { font-style: normal; width: 24px; display: grid; place-items: center; }
  .head .nodes i { writing-mode: vertical-rl; transform: rotate(180deg); font-size: .75rem; justify-items: start; max-height: 84px; overflow: hidden; white-space: nowrap; }
  u { display: block; background: var(--ink); }
  u.observing { background: none; border: 1.4px dashed var(--ink); }
  .axis { position: relative; height: 40px; font-size: .75rem; }
  .axis > * { position: absolute; white-space: nowrap; }
  .axis small { bottom: 0; transform: translateX(-50%); color: var(--dim); font-size: .75rem; }
  .axis em { top: 0; font-style: normal; transform: translateX(calc(-100% - 5px)); color: var(--body); }
  .axis em.after { transform: translateX(5px); }
  .num { padding-right: 8px; }
  .more { margin-top: 14px; }
  @media (max-width: 1180px) { .row { grid-template-columns: 140px 70px minmax(110px, 1fr) 52px; } .wide .row { grid-template-columns: 140px calc(var(--nodes) * 20px) minmax(110px, 1fr) 52px; } .class { display: none; } .nodes i { width: 20px; } }
  @media (max-width: 700px) {
    .row, .wide .row { grid-template-columns: minmax(0, 1fr) auto; padding: 7px 0; }
    .head { display: none; }
    .nodes { order: 3; grid-column: 1 / -1; display: none; }
    .strip { order: 4; grid-column: 1 / -1; }
  }
</style>
