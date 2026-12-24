<script lang="ts">
  import MinuteBars from '../charts/MinuteBars.svelte';
  import { get } from '../lib/api';
  import { count, span } from '../lib/format';
  import { doing } from '../lib/doing.svelte';
  import { fleet, view } from '../lib/store.svelte';
  import type { Doctor, NodeView } from '../lib/types';
  import Mark from './Mark.svelte';
  import RequestTester from './RequestTester.svelte';

  let { node }: { node: NodeView } = $props();
  const away = $derived(node.link === 'stale' || node.link === 'error');
  let doctor = $state<{ busy?: boolean; error?: string; result?: Doctor }>({});
  async function checkup() {
    doctor = { busy: true };
    try {
      doctor = { result: await get<Doctor>(`/api/nodes/${encodeURIComponent(node.id)}/doctor`) };
    } catch (err) {
      doctor = { error: err instanceof Error ? err.message : String(err) };
    }
  }
</script>

<div class="sec">
  <h2>{node.id}</h2>
  <p>
    {#if node.link === 'connecting'}Connecting.
    {:else if node.shadow === null}Its mode is not known yet.
    {:else if node.shadow}Observing: detects threats but lets them through.
    {:else}Enforcing: stops the threats it detects.{/if}
  </p>
  {#if away}
    <p class="bad">{node.error ?? 'The node is not answering.'}</p>
    {#if node.last_seen}<p class="note">Last data {span(fleet.now - node.last_seen)} ago.</p>{/if}
  {/if}
  {#if !node.supported}<p class="bad">This dashboard was made for Haldir 0.3. Some data from {node.version} may be missing.</p>{/if}
  {#if node.link === 'live' && !node.live_events}<p class="bad">Its event log cannot be read, so new threats do not appear here.</p>{/if}
</div>
<div class="sec">
  <h3>Last hour</h3>
  <MinuteBars id={node.id} />
  <dl class="gap">
    {#if node.shadow}<dt><Mark verdict="seen" /></dt><dd>{count(node.hour.seen)}</dd>
    {:else}
      <dt><Mark verdict="trapped" /></dt><dd>{count(node.hour.trapped)}</dd>
      <dt><Mark verdict="dropped" /></dt><dd>{count(node.hour.dropped)}</dd>
    {/if}
  </dl>
  <p class="note small">{node.allowed_total === null ? 'This node does not count the requests it allows.' : `${count(node.allowed_total)} requests allowed since it was installed.`}</p>
</div>
<div class="sec">
  <h3>Health</h3>
  <dl>
    <dt>Service</dt><dd>{away ? 'cannot verify' : node.service_since ? `up ${span(fleet.now - node.service_since)}` : 'not known'}</dd>
    <dt>Version</dt><dd>{node.version ?? 'not known'}</dd>
    <dt>Landlock sandbox</dt><dd class={{ bad: node.landlock === false }}>{node.landlock === null ? 'not known' : node.landlock ? 'enforced' : 'not active'}</dd>
    <dt>Failed deliveries</dt><dd class={{ bad: node.dead_letters }}>{node.dead_letters === null ? 'not known' : node.dead_letters || 'none'}</dd>
    <dt>Active bans</dt><dd>{node.bans ?? 'not known'}</dd>
    <dt>Mesh peers</dt><dd>{node.peers.length ? node.peers.join(', ') : 'none'}</dd>
  </dl>
  <button class="btn gap" onclick={checkup} disabled={doctor.busy || node.link !== 'live'}>{doctor.busy ? 'Checking' : 'Run a full check'}</button>
  {#if doctor.error}<p class="bad gap">{doctor.error}</p>{/if}
  {#if doctor.result}
    <ul class="gap">
      {#each doctor.result.checks as c (c.name)}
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
      <button class="btn" onclick={() => doing.ask({ do: 'restart' }, [node.id])}>{node.stopped ? 'Start it' : 'Restart'}</button>
      {#if !node.stopped}<button class="btn" onclick={() => doing.ask({ do: 'update' }, [node.id])}>Update</button>{/if}
      <button class="btn" onclick={() => doing.ask({ do: 'rollback' }, [node.id])}>Previous version</button>
      {#if !node.stopped}<button class="btn" onclick={() => doing.ask({ do: 'test_alert' }, [node.id])}>Test alert</button>{/if}
      {#if node.dead_letters && !node.stopped}<button class="btn" onclick={() => doing.ask({ do: 'retry_deliveries' }, [node.id])}>Retry deliveries</button>{/if}
    </div>
    <p class="note small">Every change is explained first and asks for a yes.</p>
  </div>
  {#if node.link === 'live'}<RequestTester node={node.id} />{/if}
{/if}

<style>
  .acts { display: flex; flex-wrap: wrap; gap: 8px; }
  .gap { margin-top: 12px; }
  .small { font-size: 12px; margin-top: 8px; }
  ul { list-style: none; padding: 0; }
  li { padding: 4px 0; }
  small { display: block; font-size: 12px; color: var(--muted); overflow-wrap: anywhere; }
</style>
