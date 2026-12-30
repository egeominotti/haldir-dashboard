<script lang="ts">
  /** Puts nodes in one mesh. Nothing happens before the plan is read and confirmed. */
  import { get } from '../lib/api';
  import { doing } from '../lib/doing.svelte';
  import { once } from '../lib/load.svelte';
  import type { Member } from '../lib/mesh';
  import { fleet } from '../lib/store.svelte';
  import type { MeshStart } from '../lib/types';

  let { linked }: { linked: Map<string, Member> } = $props();
  const found = once(() => get<MeshStart>('/api/mesh/start'));
  const start = $derived(found.value);
  let picked = $state<Record<string, boolean | undefined>>({});
  let typed = $state<Record<string, string | undefined>>({});
  let port = $state(9092);

  const nodes = $derived(fleet.nodes.map((n) => {
    const member = linked.get(n.id);
    return { id: n.id, live: n.link === 'live', member, on: member !== undefined || (picked[n.id] ?? false), address: typed[n.id] ?? member?.address ?? start?.addresses[n.id]?.[0] ?? '' };
  }));
  const chosen = $derived(nodes.filter((n) => n.on));
  const added = $derived(chosen.filter((n) => !n.member));
  const ready = $derived(start?.tool && added.length > 0 && chosen.length > 1 && chosen.every((n) => n.live && n.address.trim()));
  $effect(() => {
    const known = [...linked.values()].find((m) => m.port)?.port;
    if (known) port = known;
  });
  function link(e: SubmitEvent) {
    e.preventDefault();
    const members = chosen.map((n) => ({ node: n.id, address: n.address.trim() }));
    doing.ask({ do: 'link', members, port }, members.map((m) => m.node), () => {
      // Others may have been picked in the meantime.
      for (const { node } of members) [picked[node], typed[node]] = [undefined, undefined];
    });
  }
</script>

<h2>{linked.size ? 'Add a node' : 'Make a mesh'}</h2>
<p>Each node gets a certificate made on this computer. The key that signs them stays in ~/.haldir/mesh and is never sent anywhere.</p>
{#if found.error}<p class="bad">{found.error}</p>
{:else if !start}<p class="note">Looking for the addresses of your nodes</p>
{:else if start.problem}<p class="bad">{start.problem}</p>
{:else}
  <form onsubmit={link}>
    {#each nodes as n (n.id)}
      <div class="node">
        <label><input type="checkbox" checked={n.on} disabled={!n.live || n.member !== undefined} onchange={(e) => (picked[n.id] = e.currentTarget.checked)} />{n.id}</label>
        {#if n.member}<span class="note">in the mesh at {n.member.address}</span>
        {:else if !n.live}<span class="note">not answering</span>
        {:else if n.on}<input class="field" list="at-{n.id}" value={n.address} oninput={(e) => (typed[n.id] = e.currentTarget.value)} aria-label="Address of {n.id} for the others" placeholder="Address the others can reach" spellcheck="false" autocomplete="off" />
          <datalist id="at-{n.id}">{#each start.addresses[n.id] ?? [] as a, i (i)}<option value={a}></option>{/each}</datalist>{/if}
      </div>
    {/each}
    <label class="port">Port they talk on<input class="field" type="number" min="1024" max="65535" bind:value={port} disabled={linked.size > 0} /></label>
    <button class="btn go" disabled={!ready}>Show what changes</button>
  </form>
{/if}

<style>
  h2 { font-size: 1.125rem; margin: 34px 0 6px; }
  p { max-width: 82ch; margin-bottom: 14px; }
  form { max-width: 620px; display: grid; gap: 4px; }
  .node { display: grid; grid-template-columns: minmax(140px, 220px) 1fr; align-items: center; gap: 12px; min-height: 40px; border-bottom: 1px solid var(--line); }
  .node label { display: flex; gap: 12px; align-items: center; color: var(--ink); cursor: pointer; }
  input[type='checkbox'] { accent-color: var(--ok); width: 15px; height: 15px; }
  .port { display: flex; align-items: center; gap: 12px; margin: 12px 0; color: var(--muted); }
  .port input { width: 110px; }
  .btn { justify-self: start; }
</style>
