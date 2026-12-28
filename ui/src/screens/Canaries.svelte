<script lang="ts">
  import Bait from '../components/Bait.svelte';
  import Plant from '../components/Plant.svelte';
  import { get } from '../lib/api';
  import { doing } from '../lib/doing.svelte';
  import { plural, span } from '../lib/format';
  import { live } from '../lib/load.svelte';
  import { fleet } from '../lib/store.svelte';
  import type { Answer, Canary } from '../lib/types';

  const KINDS: Record<string, string> = {
    route: 'decoy page', bearer_token: 'token', api_key: 'API key', aws_access_key: 'AWS key', ssh_pub_key: 'SSH key', semantic_nonce: 'hidden instruction', mcp_bait_tool: 'fake AI tool',
  };
  const NEW = [['route', 'Secret page'], ['aws-key', 'AWS key'], ['api-key', 'API key'], ['bearer', 'Access token'], ['mcp-tool', 'Fake AI tool'], ['semantic', 'Hidden instruction']] as const;
  /** One choice per node. */
  const kinds = $state<Record<string, string>>({});
  const data = live((signal) => (void doing.done, get<Answer<Canary[]>[]>('/api/canaries', {}, signal)), 30_000);
</script>

<div class="page">
  <h1>Canaries</h1>
  <p>Decoys no real visitor ever touches. Whoever does is trapped or dropped, or only recorded where the node observes. A value is shown only once, when you create it.</p>
  {#if data.error}<p class="bad">{data.error}</p>{/if}
  {#if !data.value}{#if !data.error}<p class="note">Asking every node</p>{/if}
  {:else}
    {#each data.value as a (a.node)}
      <section>
        <div class="head"><h2>{a.node}</h2>
          {#if a.ok}<div class="make"><select class="field" value={kinds[a.node] ?? 'route'} onchange={(e) => (kinds[a.node] = e.currentTarget.value)} aria-label="Kind of decoy">{#each NEW as [id, name] (id)}<option value={id}>{name}</option>{/each}</select><button class="btn" onclick={() => doing.ask({ do: 'new_canary', kind: kinds[a.node] ?? 'route' }, [a.node])}>Create a decoy</button></div>{/if}
        </div>
        {#if !a.ok || !a.data}<p class="bad">{a.error}</p>
        {:else}
          <p class="note">{plural(a.data.filter((c) => c.status === 'active').length, 'active canary', 'active canaries')}</p>
          <div class="scroll"><table>
            <thead><tr><th>Where</th><th>Number</th><th>Kind</th><th>Status</th><th>Age</th><th><span class="sr">Actions</span></th></tr></thead>
            <tbody>{#each a.data as c (c.id_hex)}<tr><td title={c.source}>{c.source}</td><td title={c.id_hex}>{c.id_hex.slice(0, 8)}</td><td>{KINDS[c.kind] ?? c.kind}</td><td class={{ bad: c.status !== 'active' }}>{c.status}</td><td>{span(fleet.now - c.created_at_ms)}</td><td class="num act">{#if c.status === 'active'}<button class="word" onclick={() => doing.ask({ do: 'revoke_canary', id: c.id_hex }, [a.node])}>Revoke</button>{/if}</td></tr>{/each}</tbody>
          </table></div>
          <Bait node={a.node} />
          <Plant node={a.node} />
        {/if}
      </section>
    {/each}
  {/if}
</div>

<style>
  .head { display: flex; flex-wrap: wrap; gap: 8px 20px; justify-content: space-between; align-items: center; }
  .make { display: flex; gap: 8px; }
  .make select { width: auto; background: var(--bg); }
  td:first-child { max-width: 34ch; }
  section { margin-top: 26px; }
  h2 { font-size: 1.03125rem; }
</style>
