<script lang="ts">
  import { untrack } from 'svelte';
  import FileEditor from '../components/FileEditor.svelte';
  import SettingsForm from '../components/SettingsForm.svelte';
  import { doing } from '../lib/doing.svelte';
  import { drafts } from '../lib/drafts.svelte';
  import { clock, list } from '../lib/format';
  import { fleet, view } from '../lib/store.svelte';

  /** The file can be read, and fixed, also where Haldir does not start. */
  const readable = $derived(fleet.nodes.filter((n) => n.link === 'live' || n.stopped));
  // A node that stops answering keeps its place, and what was typed for it.
  const node = $derived(fleet.node(view.node) ?? readable[0] ?? fleet.nodes[0]);
  const id = $derived(node?.id ?? null);
  const here = $derived(node !== undefined && readable.includes(node));
  const draft = $derived(id === null ? null : drafts.of(id));
  let shown = $state<'settings' | 'file'>('settings');

  // Every time it is opened, comes back or was changed by an action: what is on the node now.
  $effect(() => {
    void [doing.done, fleet.epoch, draft, here];
    untrack(fresh);
  });
  function fresh() {
    if (here && draft) void draft.refresh();
  }
  const others = $derived((void doing.done, drafts.waiting.filter((n) => n !== id)));
  function look(what: typeof shown) {
    shown = what;
    // The file may have been typed in since.
    if (what === 'settings') void draft?.set();
  }
  function review() {
    if (!id || !draft?.file || !draft.changed) return;
    const asked = draft;
    asked.tried = asked.text;
    doing.ask({ do: 'configure', text: asked.sent, base: draft.file.base }, [id], () => asked.refresh());
  }
</script>

<!-- Another window may have changed it. -->
<svelte:window onfocus={fresh} />
<div class="page config">
  <div class="head">
    <div><h1>Configuration</h1><p class="note">Haldir checks every change before it replaces the file, and the old one comes back if Haldir does not run with the new one.</p></div>
    <div class="pick">
      <div class="seg" role="group" aria-label="View"><button aria-pressed={shown === 'settings'} onclick={() => look('settings')}>settings</button><button aria-pressed={shown === 'file'} onclick={() => look('file')}>file</button></div>
      <select class="field" aria-label="Node" value={id} onchange={(e) => (view.node = e.currentTarget.value)}>
        {#each fleet.nodes as n (n.id)}<option value={n.id}>{n.id}{readable.includes(n) ? '' : ' (not answering)'}</option>{/each}
      </select>
    </div>
  </div>
  {#if !draft}<p class="note">No nodes yet.</p>
  {:else}
    {#if draft.error}<p class="bad say">{draft.error}</p>{/if}
    {#if !here}<p class="bad say">{id} is not answering. {draft.changed ? 'Your changes are kept here.' : ''}</p>{/if}
    {#if draft.file}
      {#if shown === 'file'}<FileEditor bind:text={draft.text} name="haldir.toml on {id}" onapply={review} />
      {:else if draft.values}{#key id}<SettingsForm {draft} version={node?.version ?? null} />{/key}
      {:else}<p class="bad say">{draft.problem} Repair it in the file.</p>{/if}
      <div class="foot">
        <button class="btn go" disabled={!draft.changed || !here} onclick={review}>Review the change</button>
        <button class="btn" disabled={!draft.changed || !here} onclick={() => draft.read()}>Discard</button>
        {#if draft.changed && draft.values && here}<button class="btn" onclick={() => draft.again()} title="If the file changed on the node, your settings are set again on the new one">Read it again, keep my settings</button>{/if}
        <span class="note">{draft.changed ? `Not applied yet.${draft.outdated ? ` The file on ${id} changed since you opened it.` : ''}` : `haldir.toml on ${id}, as it was at ${clock(draft.at)}.`}{others.length ? ` Also waiting: ${list(others)}.` : ''}</span>
      </div>
    {:else if here && !draft.error}<p class="note">Reading the file on {id}</p>{/if}
  {/if}
</div>

<style>
  .config { display: flex; flex-direction: column; overflow: auto; }
  .config > :global(.editor), .config > :global(.form) { min-height: 320px; }
  .head { display: flex; flex-wrap: wrap; gap: 10px 24px; justify-content: space-between; align-items: flex-start; margin-bottom: 14px; }
  .head p { max-width: 74ch; }
  .pick { display: flex; flex-wrap: wrap; gap: 10px; min-width: 0; }
  select { width: auto; background: var(--bg); }
  .say { margin-bottom: 12px; }
  .foot { display: flex; flex-wrap: wrap; gap: 10px; align-items: center; margin-top: 14px; }
</style>
