<script lang="ts">
  import { get } from '../lib/api';
  import { plural, span } from '../lib/format';
  import { fleet } from '../lib/store.svelte';
  import type { Answer, Canary } from '../lib/types';

  const KINDS: Record<string, string> = {
    route: 'decoy page', bearer_token: 'token', api_key: 'API key', aws_access_key: 'AWS key', ssh_pub_key: 'SSH key', semantic_nonce: 'hidden instruction', mcp_bait_tool: 'fake AI tool',
  };
  const answers = $derived.by(() => (void fleet.epoch, get<Answer<Canary[]>[]>('/api/canaries')));
</script>

<div class="page">
  <h1>Canaries</h1>
  <p>Decoys no real visitor ever touches. Whoever does is trapped or dropped. Their secret values stay on the node.</p>
  {#await answers}<p class="note">Asking every node</p>
  {:then all}
    {#each all as a (a.node)}
      <section>
        <h2>{a.node}</h2>
        {#if !a.ok || !a.data}<p class="bad">{a.error}</p>
        {:else}
          <p class="note">{plural(a.data.filter((c) => c.status === 'active').length, 'active canary', 'active canaries')}</p>
          <div class="scroll"><table>
            <thead><tr><th>Where</th><th>Kind</th><th>Status</th><th>Age</th></tr></thead>
            <tbody>{#each a.data as c (c.id_hex)}<tr><td>{c.source}</td><td>{KINDS[c.kind] ?? c.kind}</td><td class={{ bad: c.status !== 'active' }}>{c.status}</td><td>{span(fleet.now - c.created_at_ms)}</td></tr>{/each}</tbody>
          </table></div>
        {/if}
      </section>
    {/each}
  {:catch err}<p class="bad">{err.message}</p>{/await}
</div>

<style>
  section { margin-top: 26px; }
  h2 { font-size: 16.5px; }
</style>
