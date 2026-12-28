<script lang="ts">
  /** Attacks that Haldir recognised as parts of one plan. */
  import { get } from '../lib/api';
  import { list, plural, span, stamp } from '../lib/format';
  import { live } from '../lib/load.svelte';
  import { fleet, view } from '../lib/store.svelte';
  import type { Answer, Campaign } from '../lib/types';
  import { partWord, stageWord } from '../lib/words';

  const data = live((signal) => get<Answer<Campaign[]>[]>('/api/campaigns', {}, signal), 60_000);
  const all = $derived((data.value ?? []).flatMap((a) => (a.data ?? []).map((c) => ({ ...c, node: a.node }))).sort((a, b) => b.last_seen_ms - a.last_seen_ms));
  const missing = $derived((data.value ?? []).filter((a) => !a.ok).map((a) => a.node));
  let limit = $state(8);
  const what = (c: Campaign) => c.stages.map(stageWord).join(', then ');
</script>

<section class="campaigns">
  <h2>Campaigns</h2>
  {#if data.error}<p class="bad">{data.error}</p>
  {:else if !data.value}<p class="note">Loading</p>
  {:else}
    <p class="note">{all.length ? `In the last 24 hours ${plural(all.length, 'attacker')} went through more than one part of Haldir.` : missing.length === data.value.length ? '' : 'In the last 24 hours nobody went through more than one part of Haldir.'}
      {#if missing.length}<span class="bad">{list(missing)} did not answer.</span>{/if}</p>
    {#if all.length}
      <div class="scroll"><table>
        <thead><tr><th>Who</th><th>Node</th><th>What it did</th><th>Caught by</th><th class="num">Events</th><th>Last seen</th></tr></thead>
        <tbody>{#each all.slice(0, limit) as c (c.node + c.campaign_id)}
          <tr><td>{#each c.actor_ips.slice(0, 3) as ip, i (i)}<button class="word" onclick={() => view.selectActor(ip)}>{ip}</button>{' '}{/each}{c.actor_ips.length > 3 ? `and ${c.actor_ips.length - 3} more` : ''}</td>
            <td>{c.node}</td><td>{what(c)}</td><td>{c.layers.map(partWord).join(', ')}</td><td class="num">{c.event_count}</td>
            <td title={stamp(c.last_seen_ms, fleet.now)}>{span(Math.max(0, fleet.now - c.last_seen_ms))} ago</td></tr>
        {/each}</tbody>
      </table></div>
      {#if all.length > limit}<button class="btn more" onclick={() => (limit += 40)}>Show more</button>{/if}
    {/if}
  {/if}
</section>

<style>
  .campaigns { padding: 26px 24px 40px; }
  h2 { font-size: 1.125rem; margin-bottom: 6px; }
  table { margin-top: 14px; }
  .more { margin-top: 14px; }
  @media (max-width: 900px) { .campaigns { padding: 22px 16px 32px; } }
</style>
