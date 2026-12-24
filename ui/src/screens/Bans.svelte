<script lang="ts">
  import Horizon, { slotOf } from '../charts/Horizon.svelte';
  import Mark from '../components/Mark.svelte';
  import { get } from '../lib/api';
  import { list, plural, span } from '../lib/format';
  import { live } from '../lib/load.svelte';
  import { fleet, view } from '../lib/store.svelte';
  import type { Ban } from '../lib/types';

  const data = live((signal) => get<{ bans: Ban[]; missing: string[] }>('/api/bans', {}, signal));
  let text = $state('');
  let hour = $state<number | null>(null);
  let limit = $state(200);
  const bans = $derived((data.value?.bans ?? []).filter((b) => b.expires === null || b.expires > fleet.now));
  const found = $derived.by(() => {
    const q = text.trim().toLowerCase();
    return bans.filter((b) => (hour === null || slotOf(b, fleet.now) === hour) && (!q || `${b.target} ${b.node} ${b.kind}`.toLowerCase().includes(q)))
      .sort((a, b) => (a.expires ?? Infinity) - (b.expires ?? Infinity));
  });
  const targets = $derived(new Set(bans.map((b) => b.target)).size);
  const missing = $derived(data.value?.missing ?? []);
</script>

<div class="page">
  <h1>Active bans</h1>
  {#if data.error}<p class="bad">{data.error}</p>
  {:else if data.value}
    <p>{plural(bans.length, 'ban')} on {plural(targets, 'target')}.
      {#if missing.length}<span class="bad">{list(missing)} {missing.length === 1 ? 'is' : 'are'} not answering, so those bans are missing here.</span>{/if}</p>
    {#if bans.length}
      <Horizon {bans} bind:hour />
      <input class="field search" bind:value={text} placeholder="Filter by target or node" aria-label="Filter bans" spellcheck="false" autocomplete="off" />
      <div class="scroll"><table>
        <thead><tr><th>Target</th><th>Node</th><th>Effect</th><th>Kind</th><th>Lifts in</th></tr></thead>
        <tbody>{#each found.slice(0, limit) as b (`${b.node}|${b.kind}|${b.target}`)}
          <tr><td>{#if b.kind === 'ip'}<button class="word" onclick={() => view.selectActor(b.target)}>{b.target}</button>{:else}{b.target}{/if}</td>
            <td>{b.node}</td><td><Mark verdict={b.verdict} /></td><td>{b.kind}</td><td>{b.expires === null ? 'permanent' : span(b.expires - fleet.now)}</td></tr>
        {:else}<tr><td colspan="5">No ban matches.</td></tr>{/each}</tbody>
      </table></div>
      {#if found.length > limit}<button class="btn more" onclick={() => (limit += 500)}>Show {Math.min(500, found.length - limit)} more of {found.length - limit}</button>{/if}
    {/if}
  {:else}<p class="note">Loading</p>{/if}
</div>

<style>
  .search { max-width: 340px; margin-bottom: 10px; }
  .more { margin-top: 14px; }
</style>
