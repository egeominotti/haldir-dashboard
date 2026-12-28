<script lang="ts">
  import MinuteBars from '../charts/MinuteBars.svelte';
  import { explain, get, post } from '../lib/api';
  import { count, plural, room, span, spell } from '../lib/format';
  import { covers } from '../lib/series';
  import { doing } from '../lib/doing.svelte';
  import { fleet, view } from '../lib/store.svelte';
  import type { Doctor, NodeView } from '../lib/types';
  import { troubleWord, twins } from '../lib/words';
  import Deliveries from './Deliveries.svelte';
  import Mark from './Mark.svelte';
  import Report from './Report.svelte';
  import RequestTester from './RequestTester.svelte';

  let { node }: { node: NodeView } = $props();
  const away = $derived(node.link === 'stale' || node.link === 'error');
  /** Only a node that answers for a proxy counts these. Haldir keeps its totals across restarts. */
  const answers = $derived.by(() => {
    const [yes, no] = [node.allowed_total, node.refused_total];
    if (yes === null && no === null) return null;
    const start = `Since Haldir was installed here, it let ${plural(yes ?? 0, 'request')} in`;
    // Those turned away because of a ban are in this number alone: they are not new threats.
    return no ? `${start} and turned ${count(no)} away, repeated visits from banned addresses included.` : `${start}.`;
  });
  const known = $derived(covers(node, fleet.now));
  const clock = $derived(node.clock_ahead === null ? null : `Its clock is ${span(Math.abs(node.clock_ahead) * 1000)} ${node.clock_ahead > 0 ? 'ahead' : 'behind'}, so its threats show up at the wrong time.`);
  const others = $derived(twins(node, fleet.nodes));
  // A check says how things were: it goes away when Haldir stops or starts, and after an action.
  const stopped = $derived(node.stopped);
  $effect(() => {
    void [stopped, doing.done];
    doctor = {};
  });
  let met = $state(false);
  $effect(() => {
    if (node.link === 'live') met = true;
  });
  const trouble = $derived(Object.entries(node.trouble));
  /** Asked to connect again; until the node says something else, or has had the time to. */
  let trying = $state(false);
  const told = $derived(`${node.link} ${node.error}`);
  $effect(() => {
    void told;
    trying = false;
  });
  async function connect() {
    trying = true;
    await post(`/api/nodes/${encodeURIComponent(node.id)}/connect`).catch(() => (trying = false));
    setTimeout(() => (trying = false), 8000);
  }
  let doctor = $state<{ busy?: boolean; error?: string; result?: Doctor }>({});
  async function checkup() {
    doctor = { busy: true };
    try {
      doctor = { result: await get<Doctor>(`/api/nodes/${encodeURIComponent(node.id)}/doctor`) };
    } catch (err) {
      doctor = { error: explain(err) };
    }
  }
</script>

<div class="sec">
  <h2>{node.id}</h2>
  <p>
    {#if node.link === 'connecting'}{node.error ? 'Not reached yet.' : 'Connecting.'}
    {:else if node.hangs}Haldir runs here and does not answer. Whether it still stops anybody is not known.
    {:else if node.stopped}Down: nothing is detected or stopped here now.
    {:else if node.shadow === null}Its mode is not known yet.
    {:else if node.shadow}Observing: lets new threats through. Blocks that are already there stay.
    {:else}Enforcing: stops the threats it detects.{/if}
  </p>
  {#if node.link === 'connecting' && node.error}<p class="bad">{node.error}</p>{/if}
  {#if away}
    <p class="bad">{node.error ?? 'The node is not answering.'}</p>
    {#if node.last_seen}<p class="note">Last data {span(fleet.now - node.last_seen)} ago.</p>{/if}
  {/if}
  {#if !node.stopped && node.error && node.link !== 'live' && !fleet.demo}<button class="btn gap" disabled={trying} onclick={connect}>{trying ? 'Trying' : 'Try now'}</button>{/if}
  {#if node.broken && !node.stopped}<p class="bad">Its configuration has a mistake: {node.broken}. Haldir goes on with the previous one, but could not start again. <button class="word" onclick={() => view.go('config')}>Repair it</button></p>{/if}
  {#if node.unread && !node.stopped}<p class="bad">Its file has changed since Haldir read it, and Haldir goes on with what it had. Reading it again applies most changes, and a restart all of them.</p>{/if}
  {#if node.crashes >= 3}<p class="bad">Haldir ended by itself and was started again {node.crashes} times in the last hour.</p>{/if}
  {#if !node.supported}<p class="bad">This dashboard was made for Haldir 0.3. Some data from {node.version} may be missing.</p>{/if}
  {#if clock}<p class="bad">{clock}</p>{/if}
  {#if others.length}<p class="bad">It is the same Haldir as {others.join(' and ')}, so its threats count more than once. <button class="word" onclick={() => view.go('setup')}>Keep only one</button></p>{/if}
  {#if node.link === 'live' && node.error}<p class="bad">{node.error}</p>{/if}
  {#if node.link === 'live' && !node.live_events}<p class="bad">{node.log_refused ? 'Its event log cannot be read' : 'It keeps no event log'}, so new threats do not appear here.</p>{/if}
</div>
<div class="sec">
  <h3>{known === null ? 'Last hour' : `Last ${spell(known)}`}</h3>
  <MinuteBars id={node.id} />
  <dl class="gap">
    {#if !node.shadow || node.hour.trapped}<dt><Mark verdict="trapped" /></dt><dd>{count(node.hour.trapped)}</dd>{/if}
    {#if !node.shadow || node.hour.dropped}<dt><Mark verdict="dropped" /></dt><dd>{count(node.hour.dropped)}</dd>{/if}
    {#if node.shadow || node.hour.seen}<dt><Mark verdict="seen" /></dt><dd>{count(node.hour.seen)}</dd>{/if}
  </dl>
  {#if answers}<p class="note small">{answers}</p>{/if}
</div>
<div class="sec">
  <h3>Health</h3>
  <dl>
    <dt>Service</dt><dd>{away ? 'not known now' : node.service_since ? `up ${span(fleet.now - node.service_since)}` : 'not known'}</dd>
    <dt>Version</dt><dd>{node.version ?? 'not known'}</dd>
    <dt>Landlock sandbox</dt><dd class={{ bad: node.landlock === false }}>{node.landlock === null ? 'not known' : node.landlock ? 'enforced' : 'not active'}</dd>
    <dt>Blocks given up on</dt><dd class={{ bad: node.dead_letters }}>{node.dead_letters === null ? 'not known' : node.dead_letters || 'none'}</dd>
    {#if node.disk}<dt>Disk of the event log</dt><dd class={{ bad: node.disk.low }}>{room(node.disk.free)} free</dd>{/if}
    <dt>Active bans</dt><dd>{node.bans ?? 'not known'}</dd>
    <dt>Mesh peers</dt><dd>{node.peers.length ? node.peers.join(', ') : 'none'}</dd>
  </dl>
  {#if node.dead_letters && node.link === 'live'}<Deliveries node={node.id} total={node.dead_letters} />{/if}
  {#if trouble.length}
    <p class="note gap">Since Haldir was installed here:</p>
    <ul>{#each trouble as [name, n] (name)}<li class="bad">{count(n)} {troubleWord(name)}</li>{/each}</ul>
  {/if}
  <button class="btn gap" onclick={checkup} disabled={doctor.busy || (node.link !== 'live' && !node.stopped)}>{doctor.busy ? 'Checking' : 'Run a full check'}</button>
  {#if doctor.error}<p class="bad gap">{doctor.error}</p>{/if}
  {#if doctor.result}
    <ul class="gap">
      {#each doctor.result.checks as c, i (i)}
        <li><span class={{ bad: c.status !== 'ok' }}>{c.name}: {c.status}</span><small>{c.detail}</small></li>
      {/each}
    </ul>
  {/if}
</div>
{#if node.link === 'live' || node.stopped}
  <div class="sec">
    <h3>{node.stopped ? 'Bring it back' : 'Change it'}</h3>
    <div class="acts">
      {#if node.stopped}<!-- Only what can help. -->
      {:else if node.shadow}<button class="btn" onclick={() => doing.ask({ do: 'enforce' }, [node.id])}>Start enforcing</button>
      {:else}<button class="btn" onclick={() => doing.ask({ do: 'observe' }, [node.id])}>Only observe</button>{/if}
      <button class="btn" onclick={() => view.go('config')}>Configuration</button>
      <button class="btn" onclick={() => doing.ask({ do: 'restart' }, [node.id])}>{node.stopped ? 'Start it again' : 'Restart'}</button>
      {#if !node.stopped}<button class="btn" onclick={() => doing.ask({ do: 'reload' }, [node.id])}>Read its file again</button>{/if}
      {#if !node.stopped}<button class="btn" onclick={() => doing.ask({ do: 'update' }, [node.id])}>Update</button>{/if}
      <button class="btn" onclick={() => doing.ask({ do: 'rollback' }, [node.id])}>Previous version</button>
      {#if !node.stopped}<button class="btn" onclick={() => doing.ask({ do: 'test_alert' }, [node.id])}>Test alert</button>{/if}
      {#if node.dead_letters && !node.stopped}<button class="btn" onclick={() => doing.ask({ do: 'retry_deliveries' }, [node.id])}>Retry deliveries</button>{/if}
    </div>
    <p class="note small">Every change is explained first and asks for a yes.</p>
  </div>
{/if}
<!-- They stay while the node is away for a moment, with what was typed in them. -->
{#if met}<RequestTester node={node.id} here={node.link === 'live'} /><Report node={node.id} here={node.link === 'live'} />{/if}

<style>
  .acts { display: flex; flex-wrap: wrap; gap: 8px; }
  .gap { margin-top: 12px; }
  .small { font-size: .75rem; margin-top: 8px; }
  ul { list-style: none; padding: 0; }
  li { padding: 4px 0; }
  small { display: block; font-size: .75rem; color: var(--muted); overflow-wrap: anywhere; }
</style>
