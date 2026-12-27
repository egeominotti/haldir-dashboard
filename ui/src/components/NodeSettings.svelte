<script lang="ts">
  import { explain, put, remove } from '../lib/api';
  import { fleet } from '../lib/store.svelte';
  import type { NodeConfig } from '../lib/types';
  import { stance, twins } from '../lib/words';

  let { node, changed }: { node: NodeConfig; changed: () => Promise<void> } = $props();
  const FIELDS = [
    ['config', 'Configuration file', '/etc/haldir/haldir.toml'],
    ['binary', 'Haldir program', '/usr/local/bin/haldir'],
    ['user', 'User that runs Haldir', 'haldir'],
    ['service', 'Name of its service', 'haldir.service'],
  ] as const;
  const seen = $derived(fleet.node(node.host));
  const others = $derived(seen ? twins(seen, fleet.nodes) : []);
  let open = $state(false);
  let leaving = $state(false);
  let busy = $state(false);
  let problem = $state<string | null>(null);
  let form = $state({ config: '', binary: '', user: '', service: '' });

  function toggle() {
    open = !open;
    leaving = false;
    problem = null;
    form = { config: node.config ?? '', binary: node.binary ?? '', user: node.user ?? '', service: node.service ?? '' };
  }
  async function send(work: () => Promise<unknown>) {
    busy = true;
    problem = null;
    try {
      await work();
      open = false;
      await changed();
    } catch (err) {
      problem = explain(err);
    }
    busy = false;
  }
  function save(e: SubmitEvent) {
    e.preventDefault();
    const [config, binary, user, service] = [form.config, form.binary, form.user, form.service].map((v) => v.trim() || null);
    void send(() => put('/api/setup/nodes', { host: node.host, config, binary, user, service }));
  }
</script>

<div class="line">
  <b>{node.host}</b>
  <span class={{ note: seen?.link === 'live', bad: seen && seen.link !== 'live' && seen.link !== 'connecting' }}>
    {#if !seen || seen.link === 'connecting'}connecting{:else if seen.link === 'live'}Haldir {seen.version}, {stance(seen.shadow)}{others.length ? `, the same as ${others.join(' and ')}` : ''}{:else}{seen.error}{/if}
  </span>
  <button class="word" aria-expanded={open} onclick={toggle}>{open ? 'Close' : 'Change'}</button>
</div>
{#if open}
  <form onsubmit={save}>
    <p class="note">Leave a field empty to let the dashboard find it.</p>
    {#each FIELDS as [key, name, example] (key)}
      <label>{name}<input class="field" bind:value={form[key]} placeholder={example} spellcheck="false" autocomplete="off" /></label>
    {/each}
    {#if problem}<p class="bad" role="alert">{problem}</p>{/if}
    <div class="acts">
      <button class="btn go" disabled={busy}>Save and connect again</button>
      {#if leaving}<button type="button" class="btn" disabled={busy} onclick={() => send(() => remove(`/api/setup/nodes/${encodeURIComponent(node.host)}`))}>Yes, stop watching {node.host}</button><button type="button" class="btn" onclick={() => (leaving = false)}>Keep it</button>
      {:else}<button type="button" class="btn" disabled={busy} onclick={() => (leaving = true)}>Stop watching</button>{/if}
    </div>
    {#if leaving}<p class="note">Nothing changes on the server: Haldir goes on working there.</p>{/if}
  </form>
{/if}

<style>
  .line { display: flex; flex-wrap: wrap; gap: 4px 20px; width: 100%; align-items: baseline; }
  .line b { min-width: 200px; }
  .line span { flex: 1 1 240px; overflow-wrap: anywhere; }
  form { display: grid; gap: 12px; width: 100%; max-width: 560px; padding: 10px 0 12px; }
  label { display: grid; gap: 4px; color: var(--muted); }
  .acts { display: flex; flex-wrap: wrap; gap: 8px; }
</style>
