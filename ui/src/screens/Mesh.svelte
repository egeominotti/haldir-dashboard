<script lang="ts">
  import { get } from '../lib/api';
  import { fleet } from '../lib/store.svelte';
  import type { Answer, Mesh, Peer } from '../lib/types';
  const answers = $derived.by(() => (void fleet.epoch, get<Answer<Mesh>[]>('/api/mesh')));
  const host = (p: Peer) => { try { return new URL(p.peer_url ?? '').host; } catch { return p.peer_url ?? 'unknown'; } };
  const days = (n: number | null | undefined) => (n == null ? 'not known' : `${n} days`);
</script>

<div class="page">
  <h1>Mesh</h1>
  <p>Nodes in a mesh share their bans: an attacker stopped on one is stopped on all of them.</p>
  {#await answers}<p class="note">Asking every node</p>
  {:then all}
    <div class="scroll"><table>
      <thead><tr><th>Node</th><th>Peer</th><th>Link</th><th>Delay</th><th>Its certificate</th><th>Peer certificate</th></tr></thead>
      <tbody>
        {#each all as a (a.node)}
          {#if !a.ok || !a.data}<tr><td>{a.node}</td><td colspan="5" class="bad">{a.error}</td></tr>
          {:else}
            {#each a.data.peers as p, i (i)}
              <tr><td>{a.node}</td><td>{host(p)}</td><td class={{ bad: !p.reachable }}>{p.reachable ? 'reachable' : (p.error ?? 'not reachable')}</td><td>{p.latency_ms == null ? 'not known' : `${p.latency_ms} ms`}</td>
                <td class={{ bad: (a.data.local_cert_days_remaining ?? 99) < 30 }}>{days(a.data.local_cert_days_remaining)}</td><td class={{ bad: (p.peer_cert_days_remaining ?? 99) < 30 }}>{days(p.peer_cert_days_remaining)}</td></tr>
            {:else}<tr><td>{a.node}</td><td colspan="5" class="note">Works alone, no peers</td></tr>{/each}
          {/if}
        {/each}
      </tbody>
    </table></div>
  {:catch err}<p class="bad">{err.message}</p>{/await}
</div>
