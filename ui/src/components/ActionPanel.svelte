<script lang="ts">
  import { tick, untrack } from 'svelte';
  /** Says what will happen on which node, waits for a yes, then says what really happened. */
  import { list } from '../lib/format';
  import { doing, type Deed } from '../lib/doing.svelte';
  import { fleet, view } from '../lib/store.svelte';
  import { STATUS_WORDS } from '../lib/words';
  import type { NodeView, Outcome, Step } from '../lib/types';
  import Copy from './Copy.svelte';
  import Diff from './Diff.svelte';

  let { deed }: { deed: Deed } = $props();

  const WORDS: Record<string, string> = {
    lift: 'Unblock', ban: 'Block', allow: 'Never block', disallow: 'Stop exempting', enforce: 'Start enforcing', observe: 'Only observe',
    restart: 'Restart', update: 'Update', rollback: 'Go back', configure: 'Apply', new_canary: 'Create', revoke_canary: 'Revoke', plant: 'Write the files', kernel: 'Load the policy', tetragon: 'Install', reload: 'Read again', link: 'Link', unlink: 'Take out', retry_deliveries: 'Retry', test_alert: 'Send',
  };
  /** The same edit cannot be right for two different files, and a decoy lives on one node. */
  const single = $derived(['configure', 'revoke_canary', 'link', 'unlink'].includes(deed.action.do));
  const word = $derived((deed.action.do === 'kernel' && deed.action.watch === 'off') || (deed.action.do === 'tetragon' && !deed.action.install) ? 'Take it away' : (WORDS[deed.action.do] ?? 'Run'));
  const names = $derived(deed.ready.map((s) => s.node));
  /** Nodes that would go through exactly the same are described once. */
  const groups = $derived.by(() => {
    const same: Record<string, { nodes: string[]; step: Step }> = {};
    for (const step of deed.plan?.steps ?? []) (same[JSON.stringify({ ...step, node: '' })] ??= { nodes: [], step }).nodes.push(step.node);
    return Object.values(same);
  });
  const results = $derived.by(() => {
    const same: Record<string, { nodes: string[]; outcome: Outcome }> = {};
    for (const o of deed.outcomes ?? []) (same[JSON.stringify([o.status, o.text, o.bait])] ??= { nodes: [], outcome: o }).nodes.push(o.node);
    return Object.values(same);
  });
  /** The server says what can be done where Haldir is stopped. */
  const within = (n: NodeView) => n.link === 'live' || n.stopped;
  let heading = $state<HTMLElement>();
  // The keyboard comes here with the question and goes back with the answer.
  const before = document.activeElement;
  $effect(() => {
    // What comes back by itself does not take the keyboard from whoever is typing.
    if (untrack(() => deed.outcomes || deed.error)) return;
    heading?.focus();
    // Only then is it known whether another question follows, and is what was behind it back.
    return () => void tick().then(() => !doing.deed && before instanceof HTMLElement && before.isConnected && before.focus({ preventScroll: true }));
  });
  const toggle = (id: string) => deed.choose(deed.nodes.includes(id) ? deed.nodes.filter((n) => n !== id) : [...deed.nodes, id]);
</script>

<div class="sec">
  <h2 tabindex="-1" bind:this={heading}>{deed.plan?.title ?? word}</h2>
  <div role="status">{#if deed.outcomes}<p>{deed.outcomes.every((o) => o.status === 'done') ? (fleet.demo || deed.action.do === 'test_alert' ? 'Done.' : 'Done, and checked on the node.') : 'Not everything went well.'}</p>
  {:else if deed.running}<p>Running. You can do something else, it goes on.</p>
  {:else if deed.lost}<p class="bad">The answer never came, so how it ended is not known. It may have happened.</p>
  {:else}<p class="note">Nothing has changed yet.</p>{/if}</div>
</div>

{#if deed.outcomes}
  {#each results as { nodes, outcome: o } (nodes[0])}
    <div class="sec">
      <h3>{list(nodes)}</h3>
      <p class={['status', o.status]}>{STATUS_WORDS[o.status]}</p>
      <p class="text">{o.text}</p>
      {#if o.bait}<pre class="bait">{o.bait}</pre><Copy text={o.bait} name="Copy the decoy" /><p class="note">It is not shown again.</p>{/if}
    </div>
  {/each}
  <div class="sec"><button class="btn" onclick={() => doing.close()}>Close</button></div>
{:else if deed.lost}
  <div class="sec">
    <h3>{list(names)}</h3>
    <p class="text">{deed.error}</p>
    <p class="note">Activity has what was written down. Look at the node before you try again.</p>
  </div>
  <div class="sec bar"><button class="btn go" onclick={() => (view.go('activity'), doing.close())}>Open Activity</button><button class="btn" onclick={() => doing.close()}>Close</button></div>
{:else}
  {#if !single && fleet.nodes.length > 1}
    <fieldset class="sec" disabled={deed.running}>
      <legend>Where</legend>
      <div class="nodes">
        {#each fleet.nodes as n (n.id)}
          <label class={{ off: !within(n) }}><input type="checkbox" checked={deed.nodes.includes(n.id)} disabled={!within(n)} onchange={() => toggle(n.id)} />{n.id}</label>
        {/each}
      </div>
    </fieldset>
  {/if}
  {#if deed.error}<div class="sec"><p class="bad">{deed.error}</p></div>
  {:else if !deed.nodes.length}<div class="sec"><p class="note">Choose at least one node.</p></div>
  {:else if !deed.plan}<div class="sec"><p class="note">Asking {list(deed.nodes)} what would happen</p></div>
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
    {#if deed.expired}{#if !deed.error}<p class="note">This was prepared a while ago.</p>{/if}<button class="btn go" onclick={() => deed.choose(deed.nodes)}>Look again</button>
    {:else}<!-- The second half of a double click on what opened this is not a yes. --><button class="btn go" disabled={!names.length || deed.running} onclick={(e) => e.detail < 2 && deed.run()}>{deed.running ? 'Running' : names.length > 1 ? `${word} on ${names.length} nodes` : names.length ? `${word} on ${names[0]}` : word}</button>{/if}
    <button class="btn" onclick={() => doing.close()}>{deed.running ? 'Hide' : 'Cancel'}</button>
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
