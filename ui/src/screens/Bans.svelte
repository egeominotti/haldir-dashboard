<script lang="ts">
  import Horizon, { slotOf } from '../charts/Horizon.svelte';
  import Mark from '../components/Mark.svelte';
  import { get } from '../lib/api';
  import { doing } from '../lib/doing.svelte';
  import { list, plural, span } from '../lib/format';
  import { live } from '../lib/load.svelte';
  import { fleet, view } from '../lib/store.svelte';
  import type { Ban } from '../lib/types';
  import { banWord, ORDERED } from '../lib/words';

  const data = live((signal) => (void doing.done, get<{ bans: Ban[]; missing: string[] }>('/api/bans', {}, signal)));
  let target = $state('');
  let secs = $state('86400');
  /** Never blocked, and on which nodes. */
  const exempt = $derived.by(() => {
    const nets: Record<string, string[]> = {};
    for (const n of fleet.nodes) for (const net of n.allowlist) (nets[net] ??= []).push(n.id);
    return Object.entries(nets).sort(([a], [b]) => a.localeCompare(b));
  });
  function block(e: SubmitEvent) {
    e.preventDefault();
    const asked = target;
    // Another one may have been typed in the meantime.
    doing.ask({ do: 'ban', target: asked.trim(), secs: Number(secs) }, fleet.live.map((n) => n.id), () => (target = target === asked ? '' : target));
  }
  /** Everywhere it is blocked, and on the peers of those nodes. */
  function lift(what: string) {
    const nodes = bans.filter((b) => b.target === what).map((b) => b.node);
    doing.ask({ do: 'lift', target: what, mesh: fleet.nodes.some((n) => n.peers.length && nodes.includes(n.id)) }, nodes);
  }
  let text = $state('');
  let hour = $state<number | null>(null);
  let limit = $state(200);
  const bans = $derived((data.value?.bans ?? []).filter((b) => b.expires === null || b.expires > fleet.now));
  const found = $derived.by(() => {
    const q = text.trim().toLowerCase();
    return bans.filter((b) => (hour === null || slotOf(b, fleet.now) === hour) && (!q || `${b.target} ${b.node} ${b.kind}`.toLowerCase().includes(q)))
      .sort((a, b) => (a.expires ?? Infinity) - (b.expires ?? Infinity));
  });
  /** A row stays the same row when the list is read again. */
  const rows = $derived.by(() => {
    const seen: Record<string, number> = {};
    return found.slice(0, limit).map((b) => {
      const key = [b.node, b.kind, b.target, b.session].join(' ');
      return { b, key: `${key} ${(seen[key] = (seen[key] ?? 0) + 1)}` };
    });
  });
  const ordered = $derived(bans.filter((b) => b.verdict === 'seen').length);
  const targets = $derived(new Set(bans.filter((b) => b.verdict !== 'seen').map((b) => b.target)).size);
  const missing = $derived(data.value?.missing ?? []);
</script>

<div class="page">
  <h1>Active bans</h1>
  <form class="new" onsubmit={block}>
    <input class="field" bind:value={target} placeholder="Address or network" aria-label="Address or network" spellcheck="false" autocomplete="off" required />
    <select class="field" bind:value={secs} aria-label="For how long"><option value="3600">1 hour</option><option value="86400">1 day</option><option value="604800">7 days</option><option value="2592000">30 days</option></select>
    <button class="btn">Block</button>
    <button class="btn" type="button" disabled={!target.trim()} onclick={() => view.selectActor(target.trim())}>Look up</button>
  </form>
  {#if data.error}<p class="bad">{data.error}</p>
  {:else if data.value}
    <p>{missing.length === fleet.nodes.length ? 'Not known.' : `${plural(bans.length - ordered, 'ban')} on ${plural(targets, 'target')}${ordered ? `, and ${plural(ordered, 'isolation')} ordered` : ''}.`}
      {#if missing.length}<span class="bad">{list(missing)} {missing.length === 1 ? 'does' : 'do'} not list {missing.length === 1 ? 'its' : 'their'} bans now, so they are missing here.</span>{/if}</p>
    {#if bans.length}
      <Horizon {bans} bind:hour />
      <input class="field search" bind:value={text} placeholder="Filter by target or node" aria-label="Filter bans" spellcheck="false" autocomplete="off" />
      <div class="scroll"><table>
        <thead><tr><th>Target</th><th>Lifts in</th><th>Node</th><th>Effect</th><th>Kind</th><th><span class="sr">Actions</span></th></tr></thead>
        <tbody>{#each rows as { b, key } (key)}
          <tr><td>{#if b.kind === 'ip' || b.kind === 'session' || b.kind === 'workload'}<button class="word" onclick={() => view.selectActor(b.target)}>{b.target}</button>{:else}{b.target}{/if}</td>
            <td>{b.expires === null ? 'never' : span(b.expires - fleet.now)}</td><td>{b.node}</td><td><Mark verdict={b.verdict} text={banWord(b)} /></td><td>{b.kind}</td>
            <td class="num act">{#if b.kind === 'ip' || b.kind === 'cidr' || b.kind === 'session'}<button class="word" onclick={() => lift(b.target)}>Unblock</button>{/if}</td></tr>
        {:else}<tr><td colspan="6">No ban matches.</td></tr>{/each}</tbody>
      </table></div>
      {#if found.some((b) => b.verdict === 'seen')}<p class="note">{ORDERED}</p>{/if}
      {#if found.length > limit}<button class="btn more" onclick={() => (limit += 500)}>Show {Math.min(500, found.length - limit)} more of {found.length - limit}</button>{/if}
    {/if}
  {:else}<p class="note">Loading</p>{/if}
  <h2>Never blocked</h2>
  {#if exempt.length}
    <div class="scroll"><table>
      <thead><tr><th>Address or network</th><th>Nodes</th><th><span class="sr">Actions</span></th></tr></thead>
      <tbody>{#each exempt as [net, nodes] (net)}<tr><td>{net}</td><td>{nodes.length === fleet.nodes.length ? 'all' : nodes.join(', ')}</td><td class="num act"><button class="word" onclick={() => doing.ask({ do: 'disallow', target: net }, nodes)}>Remove</button></td></tr>{/each}</tbody>
    </table></div>
  {:else}<p class="note">Nobody. When a customer is stopped by mistake, look up the address and choose Never block.</p>{/if}
</div>

<style>
  .new { display: flex; flex-wrap: wrap; gap: 8px; margin: 12px 0 18px; }
  .new input { width: 280px; }
  .new select { width: auto; background: var(--bg); }
  h2 { font-size: 1.03125rem; margin: 34px 0 8px; }
  .search { max-width: 340px; margin-bottom: 10px; }
  .more { margin-top: 14px; }
</style>
