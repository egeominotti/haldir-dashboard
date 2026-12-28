<script lang="ts">
  /** Blocks that a firewall, a service or a peer never got, and why. */
  import { explain, get } from '../lib/api';
  import { doing } from '../lib/doing.svelte';
  import { plural, stamp } from '../lib/format';
  import { fleet } from '../lib/store.svelte';
  import type { Delivery } from '../lib/types';

  let { node, total }: { node: string; total: number } = $props();
  let open = $state(false);
  // On its own, or every news about the node would ask again.
  const path = $derived(`/api/nodes/${encodeURIComponent(node)}/deliveries`);
  const list = $derived(open ? (void doing.done, get<Delivery[]>(path)) : null);
  const ORDERS: Record<string, string> = { tarpit: 'Trap for', drop: 'Block of', isolate: 'Isolation of', revoke: 'End of decoy', audit: 'Note about' };
  const what = (d: Delivery) => `${ORDERS[d.kind?.split('_')[0] ?? ''] ?? 'Order about'} ${d.target ?? 'something that cannot be read'}`;
</script>

<details bind:open>
  <summary>What was not delivered</summary>
  {#if list}
    {#await list}<p class="note">Asking {node}</p>
    {:then all}
      <ul>{#each all.slice(0, 20) as d (d.id)}<li>{what(d)}<small>{d.why || 'No reason was given'}. {plural(d.attempts, 'try', 'tries')}, last {stamp(d.ts, fleet.now)}.</small></li>{:else}<li class="note">Nothing any more.</li>{/each}</ul>
      {#if all.length > 20}<p class="note">And {Math.max(total, all.length) - 20} more.</p>{/if}
    {:catch err}<p class="bad">{explain(err)}</p>{/await}
  {/if}
</details>

<style>
  details { margin-top: 10px; }
  summary { cursor: pointer; color: var(--ink); width: fit-content; }
  ul { list-style: none; padding: 0; }
  li { padding: 4px 0; overflow-wrap: anywhere; }
  small { display: block; font-size: .75rem; color: var(--muted); }
</style>
