<script lang="ts">
  /** Says what will happen on which node, waits for a yes, then says what really happened. */
  import { list } from '../lib/format';
  import { doing } from '../lib/doing.svelte';
  import { fleet } from '../lib/store.svelte';
  import { STATUS_WORDS } from '../lib/words';
  import type { NodeView, Outcome, Step } from '../lib/types';
  import Copy from './Copy.svelte';
  import Diff from './Diff.svelte';

  const WORDS: Record<string, string> = {
    lift: 'Unblock', ban: 'Block', allow: 'Never block', disallow: 'Stop exempting', enforce: 'Start enforcing', observe: 'Only observe',
    restart: 'Restart', update: 'Update', rollback: 'Go back', configure: 'Apply', new_canary: 'Create', revoke_canary: 'Revoke', plant: 'Write the files', kernel: 'Load the policy', reload: 'Read again', link: 'Link', unlink: 'Take out', retry_deliveries: 'Retry', test_alert: 'Send',
  };
  /** The same edit cannot be right for two different files, and a decoy lives on one node. */
  const single = $derived(['configure', 'revoke_canary', 'link', 'unlink'].includes(doing.action?.do ?? ''));
  const word = $derived(doing.action?.do === 'kernel' && doing.action.watch === 'off' ? 'Take it away' : (WORDS[doing.action?.do ?? ''] ?? 'Run'));
  const names = $derived(doing.ready.map((s) => s.node));
  /** Nodes that would go through exactly the same are described once. */
  const groups = $derived.by(() => {
    const same: Record<string, { nodes: string[]; step: Step }> = {};
    for (const step of doing.plan?.steps ?? []) (same[JSON.stringify({ ...step, node: '' })] ??= { nodes: [], step }).nodes.push(step.node);
    return Object.values(same);
  });
  const results = $derived.by(() => {
    const same: Record<string, { nodes: string[]; outcome: Outcome }> = {};
    for (const o of doing.outcomes ?? []) (same[JSON.stringify([o.status, o.text, o.bait])] ??= { nodes: [], outcome: o }).nodes.push(o.node);
    return Object.values(same);
  });
  /** The server says what can be done where Haldir is stopped. */
  const within = (n: NodeView) => n.link === 'live' || n.stopped;
  let heading = $state<HTMLElement>();
  // The keyboard comes here with the question and goes back with the answer.
  const before = document.activeElement;
  $effect(() => {
    heading?.focus();
    return () => before instanceof HTMLElement && before.isConnected && before.focus({ preventScroll: true });
  });
  const toggle = (id: string) => doing.choose(doing.nodes.includes(id) ? doing.nodes.filter((n) => n !== id) : [...doing.nodes, id]);
</script>

<div class="sec">
  <h2 tabindex="-1" bind:this={heading}>{doing.plan?.title ?? word}</h2>
  <div role="status">{#if doing.outcomes}<p>{doing.outcomes.every((o) => o.status === 'done') ? (fleet.demo || doing.action?.do === 'test_alert' ? 'Done.' : 'Done, and checked on the node.') : 'Not everything went well.'}</p>
  {:else if doing.running}<p>Running. You can leave this page, it goes on.</p>
  {:else}<p class="note">Nothing has changed yet.</p>{/if}</div>
</div>

{#if doing.outcomes}
  {#each results as { nodes, outcome: o } (nodes[0])}
    <div class="sec">
      <h3>{list(nodes)}</h3>
      <p class={['status', o.status]}>{STATUS_WORDS[o.status]}</p>
      <p class="text">{o.text}</p>
      {#if o.bait}<pre class="bait">{o.bait}</pre><Copy text={o.bait} name="Copy the decoy" /><p class="note">It is not shown again.</p>{/if}
    </div>
  {/each}
  <div class="sec"><button class="btn" onclick={() => doing.close()}>Close</button></div>
{:else}
  {#if !single && fleet.nodes.length > 1}
    <fieldset class="sec" disabled={doing.running}>
      <legend>Where</legend>
      <div class="nodes">
        {#each fleet.nodes as n (n.id)}
          <label class={{ off: !within(n) }}><input type="checkbox" checked={doing.nodes.includes(n.id)} disabled={!within(n)} onchange={() => toggle(n.id)} />{n.id}</label>
        {/each}
      </div>
    </fieldset>
  {/if}
  {#if doing.error}<div class="sec"><p class="bad">{doing.error}</p></div>
  {:else if !doing.nodes.length}<div class="sec"><p class="note">Choose at least one node.</p></div>
  {:else if !doing.plan}<div class="sec"><p class="note">Asking {list(doing.nodes)} what would happen</p></div>
  {:else}
    {#each groups as { nodes, step: s } (nodes[0])}
      <div class="sec">
        <h3>{list(nodes)}</h3>
        {#if s.problem}<p class="bad">{s.problem}</p>
        {:else}
          <ul>{#each s.effects as e, i (i)}<li>{e}</li>{/each}</ul>
          {#each s.warnings as w, i (i)}<p class="warn">{w}</p>{/each}
          {#if s.diff.length}<Diff lines={s.diff} />{/if}
        {/if}
      </div>
    {/each}
  {/if}
  <div class="sec bar">
    {#if doing.expired}<p class="note">This was prepared a while ago.</p><button class="btn go" onclick={() => doing.choose(doing.nodes)}>Look again</button>
    {:else}<button class="btn go" disabled={!names.length || doing.running} onclick={() => doing.run()}>{doing.running ? 'Running' : names.length > 1 ? `${word} on ${names.length} nodes` : names.length ? `${word} on ${names[0]}` : word}</button>{/if}
    <button class="btn" disabled={doing.running} onclick={() => doing.close()}>Cancel</button>
  </div>
{/if}

<style>
  h2:focus { outline: none; }
  fieldset { border: 0; min-width: 0; margin: 0; }
  legend { font: 400 1.03125rem Departure, JB, monospace; color: var(--ink); float: left; width: 100%; margin-bottom: 8px; }
  .nodes { clear: both; display: flex; flex-wrap: wrap; gap: 6px 20px; }
  label { display: inline-flex; gap: 8px; align-items: center; cursor: pointer; color: var(--ink); min-height: 24px; }
  label.off { color: var(--dim); cursor: not-allowed; }
  input { appearance: none; width: 13px; height: 13px; border: 1px solid var(--line2); }
  input:checked { background: var(--ink); border-color: var(--ink); box-shadow: inset 0 0 0 2px var(--panel); }
  ul { padding: 0; list-style: none; }
  li + li, li + :global(p) { margin-top: 8px; }
  .warn { border-left: 2px solid var(--warn); padding: 2px 0 2px 12px; margin-top: 12px !important; color: var(--alert); }
  .status { color: var(--ink); font-weight: 600; }
  .status::before { content: ''; display: inline-block; width: 9px; height: 9px; margin-right: 9px; border: 1.5px solid var(--warn); }
  .status.done::before { background: var(--ok); border-color: var(--ok); }
  .status.failed::before { background: var(--crit); border-color: var(--crit); }
  .text { overflow-wrap: anywhere; }
  .bait { font: inherit; color: var(--ink); border: 1px solid var(--line2); padding: 10px 12px; margin: 12px 0; white-space: pre-wrap; overflow-wrap: anywhere; }
  .bar { display: flex; flex-wrap: wrap; gap: 10px; position: sticky; bottom: 0; background: var(--panel); border-top: 1px solid var(--line); }
  .bar p { flex-basis: 100%; }
</style>
