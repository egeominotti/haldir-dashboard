<script lang="ts">
  import { get } from '../lib/api';
  import { doing } from '../lib/doing.svelte';
  import { fleet, view } from '../lib/store.svelte';

  /** The file can be read, and fixed, also where Haldir does not start. */
  const readable = $derived(fleet.nodes.filter((n) => n.link === 'live' || n.stopped));
  const id = $derived((readable.find((n) => n.id === view.node) ?? readable[0])?.id ?? null);
  let text = $state('');
  let file = $state.raw<{ text: string; base: string } | null>(null);
  let error = $state<string | null>(null);
  let area = $state<HTMLTextAreaElement>();
  let top = $state(0);
  const changed = $derived(file !== null && text !== file.text);
  const lines = $derived(text.split('\n').length);

  $effect(() => {
    if (id) void open(id);
  });
  async function open(node: string) {
    file = error = null;
    try {
      const read = await get<{ text: string; base: string }>(`/api/nodes/${encodeURIComponent(node)}/config`);
      if (node !== id) return;
      file = read;
      text = read.text;
    } catch (err) {
      if (node === id) error = err instanceof Error ? err.message : String(err);
    }
  }
  function review() {
    if (id && file) doing.ask({ do: 'configure', text, base: file.base }, [id], () => open(id));
  }
  function onkeydown(e: KeyboardEvent) {
    if ((e.metaKey || e.ctrlKey) && e.key === 'Enter' && changed) review();
  }
</script>

<div class="page config">
  <div class="head">
    <div><h1>Configuration</h1><p class="note">Haldir checks every change before it replaces the file, and the old one comes back if anything goes wrong.</p></div>
    <select class="field" aria-label="Node" value={id} disabled={changed} onchange={(e) => view.selectNode(e.currentTarget.value)}>
      {#each fleet.nodes as n (n.id)}<option value={n.id} disabled={!readable.includes(n)}>{n.id}</option>{/each}
    </select>
  </div>
  {#if error}<p class="bad">{error}</p>
  {:else if !id}<p class="note">No node is answering.</p>
  {:else if !file}<p class="note">Reading the file on {id}</p>
  {:else}
    <div class="editor">
      <div class="gutter" aria-hidden="true"><div style:transform="translateY({-top}px)">{#each { length: lines } as _, i (i)}<span>{i + 1}</span>{/each}</div></div>
      <textarea bind:value={text} bind:this={area} onscroll={() => (top = area?.scrollTop ?? 0)} {onkeydown} spellcheck="false" autocomplete="off" wrap="off" aria-label="haldir.toml on {id}"></textarea>
    </div>
    <div class="foot">
      <button class="btn go" disabled={!changed} onclick={review}>Review the change</button>
      <button class="btn" disabled={!changed} onclick={() => (text = file?.text ?? '')}>Discard</button>
      <span class="note">{changed ? 'Not applied yet.' : `haldir.toml on ${id}, as it is now.`}</span>
    </div>
  {/if}
</div>

<style>
  .config { display: flex; flex-direction: column; overflow: hidden; }
  .head { display: flex; flex-wrap: wrap; gap: 10px 24px; justify-content: space-between; align-items: flex-start; margin-bottom: 14px; }
  .head p { max-width: 74ch; }
  select { width: auto; background: var(--bg); }
  .editor { flex: 1; min-height: 0; display: grid; grid-template-columns: 48px minmax(0, 1fr); border: 1px solid var(--line2); }
  .editor:focus-within { border-color: var(--muted); }
  .gutter { overflow: hidden; border-right: 1px solid var(--line); color: var(--dim); text-align: right; padding: 12px 10px 0 0; user-select: none; }
  .gutter span { display: block; height: 20px; line-height: 20px; }
  textarea { font: inherit; line-height: 20px; color: var(--ink); background: none; border: 0; border-radius: 0; resize: none; outline: none; padding: 12px 14px; white-space: pre; overflow: auto; tab-size: 2; }
  .foot { display: flex; flex-wrap: wrap; gap: 10px; align-items: center; margin-top: 14px; }
</style>
