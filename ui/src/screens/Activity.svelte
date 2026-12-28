<script lang="ts">
  import { get } from '../lib/api';
  import { doing } from '../lib/doing.svelte';
  import { stamp } from '../lib/format';
  import { live } from '../lib/load.svelte';
  import { fleet } from '../lib/store.svelte';
  import type { Activity } from '../lib/types';
  import { STATUS_WORDS } from '../lib/words';
  const data = live((signal) => (void doing.done, get<Activity[]>('/api/activity', {}, signal)));
</script>

<div class="page">
  <h1>Activity</h1>
  <p>Everything done to your nodes from this dashboard, and what the node showed afterwards. {fleet.demo ? 'In the demo it is forgotten when you close it.' : 'Kept in ~/.haldir/dashboard-actions.jsonl.'}</p>
  {#if data.error}<p class="bad">{data.error}</p>
  {:else if data.value?.length}
    <div class="scroll"><table>
      <thead><tr><th>When</th><th>Outcome</th><th>Node</th><th>Action</th><th>Details</th></tr></thead>
      <tbody>{#each data.value as a, i (i)}
        <tr><td>{stamp(a.ts, fleet.now)}</td><td class={{ bad: a.status !== 'done' }}>{STATUS_WORDS[a.status]}</td><td>{a.node}</td><td class="ink">{a.title}</td><td class="text">{a.text}</td></tr>
      {/each}</tbody>
    </table></div>
  {:else if data.value}<p class="note">Nothing yet.</p>{:else}<p class="note">Loading</p>{/if}
</div>

<style>
  td { vertical-align: top; }
  .ink { color: var(--ink); white-space: normal; min-width: 150px; }
  .text { white-space: normal; min-width: 200px; overflow-wrap: anywhere; }
</style>
