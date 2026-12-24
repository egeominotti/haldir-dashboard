<script lang="ts">
  import { get, post } from '../lib/api';
  import { fleet, view } from '../lib/store.svelte';

  type Hosts = { hosts: string[]; configured: string[] };
  type Probe = { ok: boolean; version: string | null; mode: string | null; shadow: boolean | null; error: string | null };
  let hosts = $state<Hosts | null>(null);
  let problem = $state<string | null>(null);
  let typed = $state('');
  let extra = $state<string[]>([]);
  let probes = $state<Record<string, Probe | 'busy'>>({});
  let picked = $state<Record<string, boolean>>({});
  let saving = $state(false);
  const text = (err: unknown) => (err instanceof Error ? err.message : String(err));

  get<Hosts>('/api/setup/hosts').then((h) => {
    hosts = h;
    for (const name of h.configured) picked[name] = true;
  }, (err) => (problem = text(err)));
  const all = $derived([...new Set([...(hosts?.configured ?? []), ...(hosts?.hosts ?? []), ...extra])]);
  const chosen = $derived(all.filter((h) => picked[h]));

  async function probe(host: string) {
    probes[host] = 'busy';
    try {
      probes[host] = await post<Probe>('/api/setup/probe', { host });
    } catch (err) {
      probes[host] = { ok: false, version: null, mode: null, shadow: null, error: text(err) };
    }
  }
  function toggle(host: string, on: boolean) {
    picked[host] = on;
    if (on && !probes[host]) void probe(host);
  }
  function add(e: SubmitEvent) {
    e.preventDefault();
    const host = typed.trim();
    if (!host) return;
    if (!all.includes(host)) extra.push(host);
    toggle(host, true);
    typed = '';
  }
  async function save() {
    saving = true;
    problem = null;
    try {
      await post('/api/setup/nodes', { hosts: chosen });
      view.go('fleet');
    } catch (err) {
      problem = text(err);
    }
    saving = false;
  }
</script>

<div class="page">
  <h1>Connect your nodes</h1>
  <p>These are the names in your SSH configuration. Pick the servers that run Haldir. The dashboard connects with your own <b>ssh</b> and installs nothing on them.</p>
  {#if fleet.demo}<p class="bad">This is a demo with invented nodes. Start haldir-dashboard without --demo to connect real ones.</p>
  {:else}
    {#if problem}<p class="bad">{problem}</p>{/if}
    {#if hosts}
      <ul>
        {#each all as host (host)}
          {const p = $derived(probes[host])}
          <li>
            <label><input type="checkbox" checked={picked[host] ?? false} onchange={(e) => toggle(host, e.currentTarget.checked)} />{host}</label>
            {#if p === 'busy'}<span class="note">connecting</span>
            {:else if p?.ok}<span>Haldir {p.version}, {p.shadow ? 'observing' : 'enforcing'}</span>
            {:else if p}<span class="bad">{p.error}</span> <button class="word" onclick={() => probe(host)}>Try again</button>
            {:else if hosts.configured.includes(host)}<span class="note">connected before</span>{/if}
          </li>
        {:else}<li class="note">No names in ~/.ssh/config. Add one below.</li>{/each}
      </ul>
      <form onsubmit={add}><input class="field" bind:value={typed} placeholder="user@server or an SSH name" aria-label="Server" spellcheck="false" autocomplete="off" /><button class="btn">Add</button></form>
      <button class="btn go" onclick={save} disabled={saving || (!chosen.length && !hosts.configured.length)}>{saving ? 'Saving' : `Watch ${chosen.length} ${chosen.length === 1 ? 'node' : 'nodes'}`}</button>
    {:else if !problem}<p class="note">Reading your SSH configuration</p>{/if}
  {/if}
</div>

<style>
  ul { list-style: none; padding: 0; max-width: 860px; border-top: 1px solid var(--line); }
  li { display: flex; gap: 6px 20px; padding: 9px 0; border-bottom: 1px solid var(--line); flex-wrap: wrap; }
  label { display: flex; align-items: center; gap: 12px; color: var(--ink); min-width: 220px; cursor: pointer; }
  input[type='checkbox'] { accent-color: var(--ok); width: 15px; height: 15px; }
  form { display: flex; gap: 8px; max-width: 440px; margin: 18px 0; }
</style>
