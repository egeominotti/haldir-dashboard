<script lang="ts">
  import MeshLink from '../components/MeshLink.svelte';
  import { get } from '../lib/api';
  import { doing } from '../lib/doing.svelte';
  import { plural } from '../lib/format';
  import { live } from '../lib/load.svelte';
  import { hostOf, members, nameOf } from '../lib/mesh';
  import type { Answer, Mesh, Peer } from '../lib/types';

  const data = live((signal) => (void doing.done, get<Answer<Mesh>[]>('/api/mesh', {}, signal)), 30_000);
  const all = $derived(data.value ?? []);
  const linked = $derived(members(all));
  const days = (n: number | null | undefined) => (n == null ? 'not known' : plural(n, 'day'));
  /** Every node that has something to forget, and the one that leaves. */
  function leave(name: string, address: string) {
    const near = all.filter((a) => a.data?.peers.some((p) => hostOf(p.peer_url) === address)).map((a) => a.node);
    doing.ask({ do: 'unlink', node: name, address }, [...new Set([...near, ...(all.some((a) => a.ok && a.node === name) ? [name] : [])])]);
  }
  const strangers = $derived([...new Map(all.flatMap((a) => a.data?.peers ?? []).filter((p) => !linked.has(nameOf(p, all))).map((p) => [hostOf(p.peer_url), p] as [string, Peer])).keys()]);
</script>

<div class="page">
  <h1>Mesh</h1>
  <p>Nodes in a mesh share their bans: an attacker stopped on one is stopped on all that enforce.</p>
  {#if data.error}<p class="bad">{data.error}</p>{/if}
  {#if !data.value}{#if !data.error}<p class="note">Asking every node</p>{/if}
  {:else}
    <div class="scroll"><table>
      <thead><tr><th>Node</th><th>Peer</th><th>Link</th><th>Delay</th><th>Its certificate</th><th>Peer certificate</th></tr></thead>
      <tbody>
        {#each all as a (a.node)}
          {#if !a.ok || !a.data}<tr><td>{a.node}</td><td colspan="5" class="bad">{a.error}</td></tr>
          {:else}
            {#each a.data.peers as p, i (i)}
              <tr><td>{a.node}</td><td title={hostOf(p.peer_url)}>{nameOf(p, all)}</td><td class={{ bad: !p.reachable }}>{p.reachable ? 'reachable' : (p.error ?? 'does not answer')}</td><td>{p.latency_ms == null ? 'not known' : `${p.latency_ms} ms`}</td>
                <td class={{ bad: (a.data.local_cert_days_remaining ?? 99) < 30 }}>{days(a.data.local_cert_days_remaining)}</td><td class={{ bad: (p.peer_cert_days_remaining ?? 99) < 30 }}>{days(p.peer_cert_days_remaining)}</td></tr>
            {:else}<tr><td>{a.node}</td><td colspan="5" class="note">Works alone, no peers</td></tr>{/each}
          {/if}
        {/each}
      </tbody>
    </table></div>
    {#if linked.size || strangers.length}
      <h2>Take a node out</h2>
      <p>The others forget it and refuse its certificate. Do this at once when a server was broken into, even if it no longer answers.</p>
      <div class="out">
        {#each linked as [name, m] (name)}<button class="btn" onclick={() => leave(name, m.address)}>{name}</button>{/each}
        {#each strangers as address, i (i)}<button class="btn" onclick={() => leave(address, address)}>{address}</button>{/each}
      </div>
    {/if}
    <MeshLink {linked} />
  {/if}
</div>

<style>
  h2 { font-size: 1.125rem; margin: 34px 0 6px; }
  h2 + p { max-width: 82ch; margin-bottom: 14px; }
  .out { display: flex; flex-wrap: wrap; gap: 8px; }
</style>
