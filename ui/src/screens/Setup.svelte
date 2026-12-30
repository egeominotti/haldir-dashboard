<script lang="ts">
  import { untrack } from 'svelte';
  import Alerts from '../components/Alerts.svelte';
  import NodeSettings from '../components/NodeSettings.svelte';
  import { ApiError, explain, get, post } from '../lib/api';
  import { fleet, view } from '../lib/store.svelte';
  import type { Hosts, Probe } from '../lib/types';
  import { stance } from '../lib/words';

  let hosts = $state<Hosts | null>(null);
  let problem = $state<string | null>(null);
  let typed = $state('');
  let extra = $state<string[]>([]);
  let probes = $state<Record<string, Probe | 'busy'>>({});
  let picked = $state<Record<string, boolean>>({});
  let saving = $state(false);

  async function read() {
    problem = null;
    try {
      hosts = await get<Hosts>('/api/setup/hosts');
    } catch (err) {
      problem = explain(err);
    }
  }
  // Again when the dashboard is back, if it was away.
  $effect(() => {
    void fleet.epoch;
    untrack(() => hosts || void read());
  });
  const others = $derived([...new Set([...(hosts?.hosts ?? []), ...extra])].filter((h) => !hosts?.configured.includes(h)));
  const chosen = $derived(others.filter((h) => picked[h]));
  let filter = $state('');
  const listed = $derived(others.filter((h) => picked[h] || h.toLowerCase().includes(filter.trim().toLowerCase())));

  async function probe(host: string) {
    probes[host] = 'busy';
    try {
      probes[host] = await post<Probe>('/api/setup/probe', { host });
    } catch (err) {
      if (err instanceof ApiError && err.status === 400) {
        // It is not a name that ssh could use: keeping it would spoil the others.
        extra = extra.filter((h) => h !== host);
        delete picked[host];
        delete probes[host];
        problem = err.message;
        return;
      }
      probes[host] = { ok: false, version: null, mode: null, shadow: null, error: explain(err) };
    }
  }
  function toggle(host: string, on: boolean) {
    picked[host] = on;
    if (on && !probes[host]) void probe(host);
  }
  function add(e: SubmitEvent) {
    e.preventDefault();
    const host = typed.trim();
    problem = null;
    if (!host) return;
    if (hosts?.configured.some((h) => h.toLowerCase() === host.toLowerCase())) return void (problem = `${host} is already one of your nodes.`);
    if (!others.includes(host)) extra.push(host);
    toggle(host, true);
    typed = '';
  }
  async function save() {
    saving = true;
    problem = null;
    const first = !hosts?.configured.length;
    try {
      await post('/api/setup/nodes', { hosts: chosen });
      extra = [];
      picked = {};
      await read();
      if (first) view.go('fleet');
    } catch (err) {
      problem = explain(err);
    }
    saving = false;
  }
</script>

<div class="page">
  {#if fleet.demo}
    <h1>Setup</h1>
    <p class="bad">This is a demo with invented nodes. Start haldir-dashboard without --demo to connect real ones.</p>
  {:else}
    {#if hosts?.problem}
      <h1>Your settings have a mistake</h1>
      <p class="bad" role="alert">{hosts.problem}</p>
      <p>{hosts.configured.length ? 'The nodes that were there when the dashboard started are still watched. ' : ''}Nothing can be changed here until the file is repaired.</p>
      {#if problem}<p class="bad" role="alert">{problem}</p>{/if}
      <button class="btn" onclick={read}>Read it again</button>
    {:else}
    {#if hosts?.nodes.length}
      <h1>Your nodes</h1>
      <p>Haldir is found by itself where it runs as a service. Open a node to say where it is, or to stop watching it.</p>
      <ul>{#each hosts.nodes as node (node.host)}<li><NodeSettings {node} changed={read} /></li>{/each}</ul>
    {/if}
    <h1 class={{ next: hosts?.nodes.length }}>{hosts?.nodes.length ? 'Add nodes' : 'Connect your nodes'}</h1>
    <p>These are the names in your SSH configuration. Pick the servers that run Haldir. The dashboard connects with your own <b>ssh</b> and installs nothing on them unless you ask.</p>
    {#if problem}<p class="bad" role="alert">{problem}</p>{/if}
    {#if hosts}
      {#if others.length > 12}<input class="field find" bind:value={filter} placeholder="Filter {others.length} names" aria-label="Filter names" spellcheck="false" autocomplete="off" />{/if}
      <ul>
        {#each listed as host (host)}
          {const p = $derived(probes[host])}
          <li>
            <label><input type="checkbox" checked={picked[host] ?? false} onchange={(e) => toggle(host, e.currentTarget.checked)} />{host}</label>
            {#if p === 'busy'}<span class="note">connecting</span>
            {:else if p?.ok}<span>Haldir {p.version}, {stance(p.shadow)}</span>
            {:else if p}<span class="bad">{p.error}</span> <button class="word" onclick={() => probe(host)}>Try again</button>{/if}
          </li>
        {:else}<li class="note">{others.length ? 'No name matches.' : 'No other names in ~/.ssh/config. Add one below.'}</li>{/each}
      </ul>
      <form onsubmit={add}><input class="field" bind:value={typed} placeholder="SSH name or server.example" aria-label="Server" spellcheck="false" autocomplete="off" /><button class="btn">Add</button></form>
      <button class="btn go watch" onclick={save} disabled={saving || !chosen.length}>{saving ? 'Saving' : `Watch ${chosen.length || ''} ${chosen.length === 1 ? 'node' : 'nodes'}`}</button>
    {:else if !problem}<p class="note">Reading your SSH configuration</p>{/if}
    {#if hosts?.nodes.length}<Alerts />{/if}
    {/if}
  {/if}
</div>

<style>
  ul { list-style: none; padding: 0; max-width: 860px; border-top: 1px solid var(--line); }
  li { display: flex; gap: 6px 20px; padding: 9px 0; border-bottom: 1px solid var(--line); flex-wrap: wrap; }
  label { display: flex; align-items: center; gap: 12px; color: var(--ink); min-width: 220px; cursor: pointer; }
  input[type='checkbox'] { accent-color: var(--ok); width: 15px; height: 15px; }
  form { display: flex; gap: 8px; max-width: 440px; margin: 18px 0; }
  .next { margin-top: 40px; }
  .find { max-width: 440px; margin-bottom: 14px; }
  .watch { position: sticky; bottom: 0; }
  .watch[disabled] { background: var(--bg); }
</style>
